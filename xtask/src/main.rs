//! The repository's lanes: `cargo xtask <lane>`. `cargo xtask ci` runs every lane a change must
//! pass on the pinned toolchain; the others need a second toolchain or the maintainer's word list.
//!
//! Design: .notes/design/WORLDPORTS.md §09

use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use thiserror::Error;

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
        "onedep" => onedep(),
        "doc" => doc(),
        "features" => cargo(&["hack", "check", "--package", "worldports", "--each-feature", "--no-dev-deps"]),
        "nostd" => nostd(),
        "deny" => cargo(&["deny", "--all-features", "check"]),
        "lines" => lines(),
        "package" => package(),
        "msrv" => run(Command::new("cargo").args(["+1.100.0", "check", "--workspace", "--all-targets", "--all-features"])),
        "miri" => miri(),
        "docsrs" => docsrs(),
        "public-api" => public_api(bless),
        "names" => names(),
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
        \n  ci          fmt, clippy, onedep, test, doc, features, nostd (bare metal), deny, lines, package\
        \n  onedep      the README's program alone, on worldports' default features\
        \n  msrv        builds on the minimum supported Rust (1.100.0)\
        \n  miri        the crate's unit tests under Miri (nightly)\
        \n  docsrs      the docs as docs.rs builds them (nightly)\
        \n  public-api  diffs the public items against crates/worldports/public-api.txt (nightly); --bless rewrites it\
        \n  names       no private name, personal address or local path in shipped files or history ($WORLDPORTS_PRIVATE_NAMES)\n";
    io::stdout().write_all(text.as_bytes())?;
    Ok(())
}

fn ci() -> Lane {
    cargo(&["fmt", "--all", "--check"])?;
    cargo(&["clippy", "--workspace", "--all-targets", "--all-features", "--", "-D", "warnings"])?;
    onedep()?;
    test()?;
    doc()?;
    cargo(&["hack", "check", "--package", "worldports", "--each-feature", "--no-dev-deps"])?;
    nostd()?;
    cargo(&["deny", "--all-features", "check"])?;
    lines()?;
    package()
}

/// Builds the `no_std` fixture for a bare-metal target, where `std` does not exist, so any use of it
/// by worldports without the feature fails to build.
fn nostd() -> Lane {
    cargo(&["check", "--package", "nostd", "--target", "thumbv7em-none-eabihf"])
}

/// Builds and tests the `onedep` fixture on its own. In a workspace build the features of every
/// member are unified, and other members switch `std` on; alone, the fixture sees only
/// worldports' default features, as a user's `worldports = "0.1"` does.
fn onedep() -> Lane {
    cargo(&["check", "--package", "onedep"])?;
    cargo(&["test", "--package", "onedep"])
}

fn test() -> Lane {
    cargo(&["nextest", "run", "--workspace", "--all-features"])?;
    cargo(&["test", "--workspace", "--all-features", "--doc"])
}

fn doc() -> Lane {
    run(Command::new("cargo").args(["doc", "--workspace", "--all-features", "--no-deps"]).env("RUSTDOCFLAGS", "-D warnings"))
}

fn docsrs() -> Lane {
    run(Command::new("cargo")
        .args(["+nightly", "doc", "--package", "worldports", "--all-features", "--no-deps"])
        .env("RUSTDOCFLAGS", "--cfg docsrs -D warnings"))
}

fn miri() -> Lane {
    run(Command::new("cargo")
        .args(["+nightly", "miri", "test", "--package", "worldports", "--all-features", "--lib"])
        .env("MIRIFLAGS", "-Zmiri-strict-provenance"))
}

fn package() -> Lane {
    let root = root()?;
    for file in ["LICENSE-MIT", "LICENSE-APACHE", "CHANGELOG.md"] {
        if fs::read(root.join(file))? != fs::read(root.join("crates/worldports").join(file))? {
            return Err(Failure::Step(format!("crates/worldports/{file} differs from the root's copy")));
        }
    }
    let out = Command::new("cargo").args(["package", "--package", "worldports", "--list", "--allow-dirty"]).output()?;
    if !out.status.success() {
        return Err(Failure::Step(String::from_utf8_lossy(&out.stderr).into_owned()));
    }
    let listed = String::from_utf8_lossy(&out.stdout);
    let unexpected: Vec<&str> = listed.lines().filter(|f| !f.starts_with("src/") && !SHIPPED.contains(f)).collect();
    if unexpected.is_empty() {
        Ok(())
    } else {
        Err(Failure::Step(format!("ships files outside its list: {unexpected:?}")))
    }
}

fn public_api(bless: bool) -> Lane {
    let snapshot = root()?.join("crates/worldports/public-api.txt");
    let out = Command::new("cargo").args(["+nightly", "public-api", "--package", "worldports", "--all-features", "-ss"]).output()?;
    if !out.status.success() {
        return Err(Failure::Step(String::from_utf8_lossy(&out.stderr).into_owned()));
    }
    if bless {
        fs::write(&snapshot, &out.stdout)?;
        return Ok(());
    }
    if fs::read(&snapshot)? == out.stdout {
        Ok(())
    } else {
        Err(Failure::Step(
            "the public items differ from public-api.txt: review the change, then `cargo xtask public-api --bless`".into(),
        ))
    }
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
        hits.extend(words.iter().filter(|w| text.contains(w.as_str())).map(|w| format!("{file}: {w}")));
    }
    let history = git(&["log", "--all", "-p", "--format=%H %an <%ae> | %cn <%ce>%n%B"])?.to_lowercase();
    hits.extend(words.iter().filter(|w| history.contains(w.as_str())).map(|w| format!("history: {w}")));
    for who in git(&["log", "--all", "--format=%ae%n%ce"])?.lines() {
        if !who.ends_with("@users.noreply.github.com") {
            hits.push(format!("history: commit address {who}"));
        }
    }
    hits.dedup();
    if hits.is_empty() { Ok(()) } else { Err(Failure::Step(format!("refused words found: {hits:?}"))) }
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
