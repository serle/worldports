//! The repository's lanes: `cargo xtask <lane>`. `cargo xtask ci` runs every lane a change must
//! pass on the pinned toolchain; the others need a second toolchain or the maintainer's word list.

use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use thiserror::Error;

mod misuse;
mod names;
mod part_table;
mod release_scan;
mod scope;
#[cfg(test)]
mod scope_tests;
mod world_lint;
mod world_scan;

/// The files `cargo package` ships for the crate, in the order it lists them.
const SHIPPED: &[&str] = &[
    ".cargo_vcs_info.json",
    "CHANGELOG.md",
    "Cargo.lock",
    "Cargo.toml",
    "Cargo.toml.orig",
    "LICENSE-APACHE",
    "LICENSE-MIT",
    "README.md",
    "world-lint.toml",
];

/// The shipping crates, each with its own package list, public-API snapshot and docs.
const CRATES: &[&str] = &["worldports", "worldports-host", "worldports-macros"];

/// The shipping crates whose unit tests run under Miri; a proc macro's run only in the compiler.
const MIRI_CRATES: &[&str] = &["worldports", "worldports-host"];

/// The only normal dependencies the contract may have.
const CONTRACT_DEPS: &[&str] = &["thiserror", "serde", "worldports-macros", "linkme"];

/// The real-descriptor types no signature of the contract may name.
const DESCRIPTOR_TYPES: &[&str] = &["AsFd", "AsRawFd", "OwnedFd", "BorrowedFd", "RawFd"];

/// Words the contract's sources may never contain: they name its implementation.
const HOST_NAMES: &[&str] = &[
    "worldports_host",
    "worldports-host",
    "HostDescriptor",
    "HostForkGuard",
    "HostWorker",
    "LibcOs",
    "PosixShm",
    "DlLoader",
    "StdFs",
    "StdEnv",
    "ManualClock",
    "SystemClock",
    "childsafe",
    "forkserver",
    "libc::",
];

/// The longest a source file may be.
const MAX_LINES: usize = 750;

/// Why a lane failed.
#[derive(Debug, Error)]
enum Failure {
    /// A file or a command could not be read or started.
    #[error("{0}")]
    Io(#[from] io::Error),
    /// A step ran and refused the change.
    #[error("{0}")]
    Step(String),
}

type Lane = Result<(), Failure>;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let lane = args.first().map_or("help", String::as_str);
    let bless = args.iter().any(|a| a == "--bless");
    let outcome = match lane {
        "ci" => ci(),
        "fmt" => cargo(&["fmt", "--all", "--check"]),
        "clippy" => cargo(&["clippy", "--workspace", "--all-targets", "--all-features", "--", "-D", "warnings"]),
        "test" => test(),
        "hw" => hw(),
        "onedep" => onedep(),
        "misuse" => misuse::misuse(),
        "doc" => doc(),
        "features" => features(),
        "boundary" => boundary(),
        "nostd" => nostd(),
        "deny" => cargo(&["deny", "--all-features", "check"]),
        "lines" => lines(),
        "package" => package(),
        "msrv" => run(Command::new("cargo").args(["+1.100.0", "check", "--workspace", "--all-targets", "--all-features"])),
        "miri" => miri(),
        "docsrs" => docsrs(),
        "public-api" => public_api(bless),
        "names" => names::names(&args.iter().skip(1).filter(|a| !a.starts_with("--")).cloned().collect::<Vec<_>>()),
        "lint-list" => world_lint::lint_list(args.iter().any(|a| a == "--check")),
        "world-scan" => world_scan::world_scan(&args[1..]),
        "part-table" => part_table::part_table(args.iter().any(|a| a == "--check")),
        "release-scan" => release_scan::release_scan(),
        "scope" => scope::scope(),
        _ => help(),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(io::stderr(), "xtask {lane}: {e}");
            ExitCode::FAILURE
        }
    }
}

fn help() -> Lane {
    let text = "cargo xtask <lane>\n\
        \n  ci          fmt, clippy, boundary, scope, lint-list --check, part-table --check, onedep, misuse, test, doc, features, nostd (bare metal), deny, lines, package, release-scan, world-scan of a clean program\
        \n  part-table  writes the rows of `Part::methods` (crates/worldports/src/part/rows.rs) from the parts' traits; --check refuses stale ones\
        \n  lint-list   writes the world-lint list (crates/worldports/world-lint.toml) from RAW_CALLS and its table; --check refuses a stale one and resolves every path\
        \n  world-scan  `world-scan <path>..`: what code bound to a world reads behind it, in a source directory, an .rlib or a program; warnings, and no proof\
        \n  boundary    the contract's dependencies, and no name of its implementation in its sources\
        \n  scope       the crates know the kernel and the C runtime and no other library: every dependency is on the lane's list, no binding crate, `#[link]` or linking build script, every foreign function is the C library's, and no source outside tests names another shared library\
        \n  misuse      each program of tests/world/misuse ends as its first line says: refused by the compiler, stopped at its start, or run to the end\
        \n  onedep      the README's program alone, on the crates' default features, and its tests with `site_tables`\
        \n  release-scan  onedep's release binary holds no site table and no fork handlers, and each plant is caught\
        \n  msrv        builds on the minimum supported Rust (1.100.0)\
        \n  hw          the world tests with the ones that read this machine's devices (`test_hw`), then VFIO over a bound function\
        \n  miri        the crates' unit tests under Miri (nightly), the store's races under 32 seeds\
        \n  docsrs      the docs as docs.rs builds them (nightly)\
        \n  public-api  diffs each crate's public items against its public-api.txt (nightly); --bless rewrites them\
        \n  names       no private name, personal address or local path in shipped files, the history of main, HEAD and every tag, or published branch and tag names, tag messages and taggers ($WORLDPORTS_DENY_NAMES); `names <branch>..` adds branches pushed by name\n";
    io::stdout().write_all(text.as_bytes())?;
    Ok(())
}

fn ci() -> Lane {
    cargo(&["fmt", "--all", "--check"])?;
    cargo(&["clippy", "--workspace", "--all-targets", "--all-features", "--", "-D", "warnings"])?;
    boundary()?;
    scope::scope()?;
    world_lint::lint_list(true)?;
    part_table::part_table(true)?;
    onedep()?;
    misuse::misuse()?;
    test()?;
    doc()?;
    features()?;
    nostd()?;
    aarch64()?;
    cargo(&["deny", "--all-features", "check"])?;
    lines()?;
    package()?;
    release_scan::release_scan()?;
    world_scan::clean_fixture()
}

/// Builds the `no_std` fixture for a bare-metal target, where `std` does not exist, so any use of it
/// by worldports without the feature fails to build.
fn nostd() -> Lane {
    cargo(&["check", "--package", "nostd", "--target", "thumbv7em-none-eabihf"])
}

/// Lints both shipping crates for the AArch64 host, whose cycle counter (`CNTVCT_EL0`) and
/// feature read (`AT_HWCAP`) compile only there. A check needs no cross linker.
fn aarch64() -> Lane {
    for krate in ["worldports", "worldports-host"] {
        cargo(&[
            "clippy",
            "--package",
            krate,
            "--all-targets",
            "--all-features",
            "--target",
            "aarch64-unknown-linux-gnu",
            "--",
            "-D",
            "warnings",
        ])?;
    }
    cargo(&["check", "--package", "worldports", "--no-default-features", "--target", "aarch64-unknown-linux-gnu"])
}

/// Builds and tests the `onedep` fixture on its own. In a workspace build the features of every
/// member are unified, and other members switch features on; alone, the fixture sees only the
/// crates' default features, as a user's `worldports = "0.3"` does.
fn onedep() -> Lane {
    cargo(&["check", "--package", "onedep"])?;
    cargo(&["test", "--package", "onedep"])?;
    cargo(&["test", "--package", "onedep", "--features", "site_tables"])
}

/// The tests of every crate with every feature, but the tests that read the machine's devices.
fn test() -> Lane {
    cargo(&["nextest", "run", "--no-fail-fast", "--workspace", "--all-features", "--exclude", "world-tests"])?;
    cargo(&["nextest", "run", "--no-fail-fast", "--package", "world-tests"])?;
    cargo(&["test", "--workspace", "--all-features", "--doc"])
}

/// The world tests with the ones that read the machine's devices (RDMA, a card's clock): run on
/// a machine that has them. The VFIO container test among them runs when `WORLDPORTS_VFIO_GROUP`
/// names the node of a group whose functions are bound to `vfio-pci`.
fn hw() -> Lane {
    cargo(&["nextest", "run", "--package", "world-tests", "--features", "test_hw"])
}

fn doc() -> Lane {
    run(Command::new("cargo").args(["doc", "--workspace", "--all-features", "--no-deps"]).env("RUSTDOCFLAGS", "-D warnings"))
}

/// Checks each feature of each shipping crate alone.
fn features() -> Lane {
    for krate in CRATES {
        cargo(&["hack", "check", "--package", krate, "--each-feature", "--no-dev-deps"])?;
    }
    Ok(())
}

/// Holds the contract to its boundary: its normal dependencies are only those in
/// [`CONTRACT_DEPS`], and no source file names its implementation ([`HOST_NAMES`]), not even in a
/// doc link.
fn boundary() -> Lane {
    let manifest = fs::read_to_string(root()?.join("crates/worldports/Cargo.toml"))?;
    let mut refused = Vec::new();
    let mut section = String::new();
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line.to_owned();
        } else if (section == "[dependencies]" || section.ends_with(".dependencies]") && !section.contains("dev-"))
            && let Some((name, _)) = line.split_once(['=', '.'])
            && !name.trim().is_empty()
            && !CONTRACT_DEPS.contains(&name.trim())
        {
            refused.push(format!("dependency {}", name.trim()));
        }
    }
    walk(&root()?.join("crates/worldports/src"), &mut |path| {
        let text = fs::read_to_string(path)?;
        refused.extend(HOST_NAMES.iter().filter(|n| text.contains(*n)).map(|n| format!("{} names `{n}`", path.display())));
        Ok(())
    })?;
    // The public API, as the blessed snapshot records it, names no real descriptor: a double or a
    // simulator must be able to implement every signature without one.
    let api = fs::read_to_string(root()?.join("crates/worldports/public-api.txt"))?;
    for line in api.lines().filter(|l| !borrows_a_library_descriptor(l) && !crosses_to_a_library(l)) {
        refused.extend(DESCRIPTOR_TYPES.iter().filter(|t| names_word(line, t)).map(|t| format!("the public API names `{t}`: {line}")));
    }
    if refused.is_empty() {
        Ok(())
    } else {
        Err(Failure::Step(format!("the contract crosses its boundary: {refused:?}")))
    }
}

/// Whether `line` is `LibraryFd`'s own: the one contract type that holds a real descriptor, a
/// library's, borrowed. A part reads it only in `Descriptors::library_descriptor`, which a double
/// answers without looking at it, so no implementation needs a real descriptor.
fn borrows_a_library_descriptor(line: &str) -> bool {
    line.contains("worldports::LibraryFd<'_>::") || line.contains("for worldports::LibraryFd<'_>")
}

/// Whether `line` is one of the crossings of a descriptor to a library and back
/// (`LendFd::lend_fd`, `IntoOwnedFd::into_owned_fd`, `Os::adopt_fd`, and for a number given up,
/// `Os::kcmp_file_number`, `Os::adopt_fd_number` and `Os::dup_cloexec_from`): the signatures whose whole meaning is a
/// real descriptor. Each has an answer that needs none (`Unsupported`, the resource given back,
/// the `OwnedFd` handed back), so a double implements every one of them without a real
/// descriptor, which is what the rule protects.
fn crosses_to_a_library(line: &str) -> bool {
    ["::lend_fd(", "::into_owned_fd(", "::adopt_fd(", "::kcmp_file_number(", "::adopt_fd_number(", "::dup_cloexec_from("]
        .iter()
        .any(|crossing| line.contains(crossing))
}

/// Whether `line` names `word` as a whole path segment (`OwnedFd`, not `OwnedFdError`).
fn names_word(line: &str, word: &str) -> bool {
    line.match_indices(word).any(|(at, _)| {
        let before = line[..at].chars().next_back();
        let after = line[at + word.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '_') && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

fn docsrs() -> Lane {
    for krate in CRATES {
        run(Command::new("cargo")
            .args(["+nightly", "doc", "--package", krate, "--all-features", "--no-deps"])
            .env("RUSTDOCFLAGS", "--cfg docsrs -D warnings"))?;
    }
    Ok(())
}

fn miri() -> Lane {
    for krate in MIRI_CRATES {
        run(Command::new("cargo")
            .args(["+nightly", "miri", "test", "--package", krate, "--all-features", "--lib"])
            .env("MIRIFLAGS", "-Zmiri-strict-provenance"))?;
    }
    // The store's racing inserts under many schedules: one seed misses most weakened orderings.
    run(Command::new("cargo")
        .args(["+nightly", "miri", "test", "--package", "worldports", "--all-features", "--lib", "cells::tests::racing_"])
        .env("MIRIFLAGS", "-Zmiri-strict-provenance -Zmiri-many-seeds=0..32"))
}

fn package() -> Lane {
    let root = root()?;
    for krate in CRATES {
        for file in ["LICENSE-MIT", "LICENSE-APACHE", "CHANGELOG.md"] {
            if fs::read(root.join(file))? != fs::read(root.join("crates").join(krate).join(file))? {
                return Err(Failure::Step(format!("crates/{krate}/{file} differs from the root's copy")));
            }
        }
        let out = Command::new("cargo").args(["package", "--package", krate, "--list", "--allow-dirty"]).output()?;
        if !out.status.success() {
            return Err(Failure::Step(String::from_utf8_lossy(&out.stderr).into_owned()));
        }
        let listed = String::from_utf8_lossy(&out.stdout);
        let unexpected: Vec<&str> = listed.lines().filter(|f| !f.starts_with("src/") && !SHIPPED.contains(f)).collect();
        if !unexpected.is_empty() {
            return Err(Failure::Step(format!("{krate} ships files outside its list: {unexpected:?}")));
        }
    }
    Ok(())
}

fn public_api(bless: bool) -> Lane {
    for krate in CRATES {
        let snapshot = root()?.join("crates").join(krate).join("public-api.txt");
        let out = Command::new("cargo").args(["+nightly", "public-api", "--package", krate, "--all-features", "-ss"]).output()?;
        if !out.status.success() {
            return Err(Failure::Step(String::from_utf8_lossy(&out.stderr).into_owned()));
        }
        if bless {
            fs::write(&snapshot, &out.stdout)?;
        } else if fs::read(&snapshot)? != out.stdout {
            return Err(Failure::Step(format!(
                "the public items of {krate} differ from its public-api.txt: review the change, then `cargo xtask public-api --bless`"
            )));
        }
    }
    Ok(())
}

fn lines() -> Lane {
    let mut long = Vec::new();
    for dir in ["crates", "tests", "xtask"] {
        walk(&root()?.join(dir), &mut |path| {
            if path.extension().is_some_and(|e| e == "rs") {
                let n = fs::read_to_string(path)?.lines().count();
                if n > MAX_LINES {
                    long.push(format!("{} has {n} lines", path.display()));
                }
            }
            Ok(())
        })?;
    }
    if long.is_empty() {
        Ok(())
    } else {
        Err(Failure::Step(format!("files over {MAX_LINES} lines: {long:?}")))
    }
}

fn walk(dir: &Path, visit: &mut impl FnMut(&Path) -> io::Result<()>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            walk(&path, visit)?;
        } else {
            visit(&path)?;
        }
    }
    Ok(())
}

fn root() -> io::Result<PathBuf> {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest.parent().map(Path::to_path_buf).ok_or_else(|| io::Error::other("xtask lives one level below the root"))
}

fn git(args: &[&str]) -> Result<String, Failure> {
    git_in(&root()?, args)
}

/// Runs git in `dir` and returns what it printed.
fn git_in(dir: &Path, args: &[&str]) -> Result<String, Failure> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(Failure::Step(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr))))
    }
}

fn cargo(args: &[&str]) -> Lane {
    run(Command::new("cargo").args(args))
}

fn run(command: &mut Command) -> Lane {
    let status = command.current_dir(root()?).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(Failure::Step(format!("{command:?} exited with {status}")))
    }
}
