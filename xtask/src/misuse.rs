//! Builds each program of `tests/world/misuse` on its own and checks that it ends as its first
//! line says: `//! <kind>: <text>`.

use std::{fs, process::Command};

use crate::{Failure, Lane, root};

/// How a program must end, from the word before its first line's colon.
struct Kind<'a> {
    /// `error` and `warning`: the compiler refuses it. `run`: it starts and stops. `none`: it
    /// compiles. `pass`: it runs to the end and prints the text, where a clash that is the whole
    /// binary's is read without stopping it.
    word: &'a str,
    /// `-in-build`: `cargo check` passes, and the build refuses it.
    in_build: bool,
    /// `+test_util`: built with that feature of the host.
    test_util: bool,
}

impl<'a> Kind<'a> {
    fn of(kind: &'a str) -> Self {
        let (kind, test_util) = kind.strip_suffix("+test_util").map_or((kind, false), |k| (k, true));
        let (word, in_build) = kind.strip_suffix("-in-build").map_or((kind, false), |k| (k, true));
        Self { word, in_build, test_util }
    }

    /// The cargo arguments that build, or run, the program `name`.
    fn args(&self, name: &'a str) -> Vec<&'a str> {
        let verb = match (self.word, self.in_build) {
            ("run" | "pass", _) => "run",
            (_, true) => "build",
            _ => "check",
        };
        let mut args = vec![verb, "--offline", "--bin", name];
        if self.test_util {
            args.extend(["--features", "test_util"]);
        } else if matches!(self.word, "run" | "pass") {
            args.extend(["--features", "site_tables"]);
        }
        args
    }
}

/// Checks every program. The crate is a workspace of its own, built under `target/misuse` with
/// the workspace's lock file.
pub(crate) fn misuse() -> Lane {
    let root = root()?;
    let dir = root.join("tests/world/misuse");
    fs::copy(root.join("Cargo.lock"), dir.join("Cargo.lock"))?;
    let cargo = |args: &[&str]| Command::new("cargo").args(args).current_dir(&dir).env("CARGO_TARGET_DIR", root.join("target/misuse")).output();
    let mut wrong = Vec::new();
    let mut programs: Vec<_> = fs::read_dir(dir.join("src/bin"))?.collect::<Result<Vec<_>, _>>()?.into_iter().map(|e| e.path()).collect();
    programs.sort();
    for path in &programs {
        let name = path.file_stem().and_then(|n| n.to_str()).unwrap_or_default();
        let text = fs::read_to_string(path)?;
        let Some((kind, want)) = expectation(&text) else {
            wrong.push(format!("{name}: its first line is not `//! <kind>: <text>`"));
            continue;
        };
        let kind = Kind::of(kind);
        let out = cargo(&kind.args(name))?;
        let said = String::from_utf8_lossy(&out.stderr);
        let as_asked = if kind.word == "none" {
            out.status.success()
        } else if kind.word == "pass" {
            out.status.success() && String::from_utf8_lossy(&out.stdout).contains(want)
        } else {
            !out.status.success() && want.split('|').any(|w| said.contains(w))
        };
        if !as_asked || (kind.in_build && !cargo(&["check", "--offline", "--bin", name])?.status.success()) {
            wrong.push(format!("{name} ({}): wanted `{want}`, and cargo said: {}", kind.word, first_error(&said)));
        }
    }
    if wrong.is_empty() && !programs.is_empty() {
        Ok(())
    } else {
        Err(Failure::Step(format!(
            "{} of {} misuse programs did not end as their first line says: {wrong:#?}",
            wrong.len(),
            programs.len()
        )))
    }
}

/// Returns the kind and the text a program's first line asks for.
fn expectation(text: &str) -> Option<(&str, &str)> {
    text.lines()
        .next()?
        .strip_prefix("//! ")?
        .split_once(": ")
        .or_else(|| text.lines().next()?.strip_prefix("//! ")?.strip_suffix(':').map(|kind| (kind, "")))
}

/// Returns the first line of `said` that is an error, or a note that there is none.
fn first_error(said: &str) -> &str {
    said.lines().find(|l| l.starts_with("error") || l.starts_with('`')).unwrap_or("no error")
}

#[cfg(test)]
mod tests {
    use super::{Kind, expectation};

    #[test]
    fn a_first_line_names_the_kind_and_the_text() {
        assert_eq!(expectation("//! error: E0716\nfn main() {}"), Some(("error", "E0716")));
        assert_eq!(expectation("//! none: \nfn main() {}"), Some(("none", "")));
        assert_eq!(expectation("fn main() {}"), None);
    }

    #[test]
    fn a_kind_picks_the_cargo_command() {
        assert_eq!(Kind::of("error").args("p"), ["check", "--offline", "--bin", "p"]);
        assert_eq!(Kind::of("error-in-build").args("p"), ["build", "--offline", "--bin", "p"]);
        assert_eq!(Kind::of("error+test_util").args("p"), ["check", "--offline", "--bin", "p", "--features", "test_util"]);
        assert_eq!(Kind::of("run").args("p"), ["run", "--offline", "--bin", "p", "--features", "site_tables"]);
        assert_eq!(Kind::of("pass").args("p"), ["run", "--offline", "--bin", "p", "--features", "site_tables"]);
    }
}
