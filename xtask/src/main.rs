//! The repository's lanes: `cargo xtask <lane>`. `cargo xtask ci` runs every lane a change must
//! pass on the pinned toolchain; the others need a second toolchain or the maintainer's word list.

use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use thiserror::Error;

mod release_scan;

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

/// The one local path the history may hold: forktools' repository, which the workspace pinned by
/// revision before forktools was published. Built from pieces, as the lane's own word for the
/// home directory is, so this file never spells it.
fn pinned_source() -> String {
    format!("file:///{}/serle/projects/rust/forktools", "home")
}

/// The longest a source file may be.
const MAX_LINES: usize = 750;

/// The environment variable holding the comma-separated words no shipped file or commit may
/// contain. The list lives outside the repository, because the list itself would name them.
const NAMES_VAR: &str = "WORLDPORTS_PRIVATE_NAMES";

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
        "names" => names(),
        "release-scan" => release_scan::release_scan(),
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
        \n  ci          fmt, clippy, boundary, onedep, test, doc, features, nostd (bare metal), deny, lines, package, release-scan\
        \n  boundary    the contract's dependencies, and no name of its implementation in its sources\
        \n  onedep      the README's program alone, on the crates' default features, and its tests with `site_tables`\
        \n  release-scan  onedep's release binary holds no site table and no fork handlers, and each plant is caught\
        \n  msrv        builds on the minimum supported Rust (1.100.0)\
        \n  hw          the world tests with the ones that read this machine's devices (`test_hw`)\
        \n  miri        the crates' unit tests under Miri (nightly)\
        \n  docsrs      the docs as docs.rs builds them (nightly)\
        \n  public-api  diffs each crate's public items against its public-api.txt (nightly); --bless rewrites them\
        \n  names       no private name, personal address or local path in shipped files or history ($WORLDPORTS_PRIVATE_NAMES)\n";
    io::stdout().write_all(text.as_bytes())?;
    Ok(())
}

fn ci() -> Lane {
    cargo(&["fmt", "--all", "--check"])?;
    cargo(&["clippy", "--workspace", "--all-targets", "--all-features", "--", "-D", "warnings"])?;
    boundary()?;
    onedep()?;
    test()?;
    doc()?;
    features()?;
    nostd()?;
    aarch64()?;
    cargo(&["deny", "--all-features", "check"])?;
    lines()?;
    package()?;
    release_scan::release_scan()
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
/// crates' default features, as a user's `worldports = "0.2"` does.
fn onedep() -> Lane {
    cargo(&["check", "--package", "onedep"])?;
    cargo(&["test", "--package", "onedep"])?;
    cargo(&["test", "--package", "onedep", "--features", "site_tables"])
}

/// The tests of every crate with every feature, but the tests that read the machine's devices.
fn test() -> Lane {
    cargo(&["nextest", "run", "--workspace", "--all-features", "--exclude", "world-tests"])?;
    cargo(&["nextest", "run", "--package", "world-tests"])?;
    cargo(&["test", "--workspace", "--all-features", "--doc"])
}

/// The world tests with the ones that read the machine's devices (RDMA, a card's clock): run on
/// a machine that has them.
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
    for line in api.lines().filter(|l| !borrows_a_library_descriptor(l)) {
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
    Ok(())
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

fn names() -> Lane {
    let words = env::var(NAMES_VAR).map_err(|_| Failure::Step(format!("set {NAMES_VAR} to the comma-separated words to refuse")))?;
    let mut words: Vec<String> = words.split(',').map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect();
    words.push(format!("/{}/", "home"));
    let files = git(&["ls-files"])?;
    let mut hits = Vec::new();
    for file in files.lines() {
        let text = fs::read_to_string(root()?.join(file)).unwrap_or_default().to_lowercase();
        hits.extend(words.iter().filter(|w| mentions(&text, w)).map(|w| format!("{file}: {w}")));
    }
    // The history that can be published: `main` and the branch being pushed. A local branch
    // that is never pushed is not scanned.
    let history = git(&["log", "main", "HEAD", "-p", "--format=%H %an <%ae> | %cn <%ce>%n%B"])?
        .replace(&pinned_source(), "")
        .to_lowercase();
    hits.extend(words.iter().filter(|w| mentions(&history, w)).map(|w| format!("history: {w}")));
    for who in git(&["log", "main", "HEAD", "--format=%ae%n%ce"])?.lines() {
        if !who.ends_with("@users.noreply.github.com") {
            hits.push(format!("history: commit address {who}"));
        }
    }
    hits.dedup();
    if hits.is_empty() { Ok(()) } else { Err(Failure::Step(format!("refused words found: {hits:?}"))) }
}

/// Whether `text` names `word` with no letter either side: `acme-rs` and `acme_core` name `acme`,
/// `acmes` does not.
fn mentions(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        !before.is_some_and(char::is_alphabetic) && !after.is_some_and(char::is_alphabetic)
    })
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
    let out = Command::new("git").args(args).current_dir(root()?).output()?;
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
