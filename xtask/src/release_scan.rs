//! The `release-scan` lane: what a `Host` program's release binary carries that it did not ask for.

use std::{
    collections::{BTreeSet, HashMap},
    fs,
    process::Command,
};

use crate::{Failure, Lane, root};

/// The fixture's one site, which no release build may carry as text.
const SITE_NAMES: &[&str] = &["quotes.read"];

/// The cells' load-time constructor, which registers their fork handler in every program of the
/// contract.
const CELLS_CONSTRUCTOR: &str = "worldports::world::cells::fork::at_load::at_load";

/// What a scan of one binary found, one line per finding, by kind.
#[derive(Debug, Default)]
struct Findings {
    /// The site table: its link section, its symbols or a site's name.
    site_table: Vec<String>,
    /// Code of the fork crates (`childsafe`, `forkserver`).
    fork_code: Vec<String>,
    /// A constructor (an `.init_array` entry) from the fork crates.
    constructor: Vec<String>,
    /// How many functions register fork handlers (`pthread_atfork`).
    atfork: usize,
    /// Whether the cells' constructor is in `.init_array`.
    cells_constructor: bool,
}

impl Findings {
    /// Whether the build carries nothing but the cells' constructor and its fork handler.
    fn is_clean(&self) -> bool {
        self.site_table.is_empty() && self.fork_code.is_empty() && self.constructor.is_empty() && self.cells_constructor && self.atfork == 1
    }
}

/// Builds the fixture with no feature and with each plant, and holds each build to what it must
/// (or must not) carry: the cells' constructor and the one fork handler it registers in every
/// build; a site table only with `site_tables`; fork-detection code only with a fork guard, which
/// still brings no constructor and no fork handler of its own; the fork crates' constructor and a
/// second fork handler only with workers. Each check is proved by the plant that must fail it.
pub(crate) fn release_scan() -> Lane {
    let clean = scan(&build(None)?)?;
    if !clean.is_clean() {
        return Err(Failure::Step(format!(
            "the release build of onedep carries what it never asked for, or lacks the cells' fork handler: {clean:?}"
        )));
    }
    let tables = scan(&build(Some("site_tables"))?)?;
    expect("site_tables", "the site table", !tables.site_table.is_empty(), &tables)?;
    let guard = scan(&build(Some("fork_guard"))?)?;
    expect("fork_guard", "the guard's code", !guard.fork_code.is_empty(), &guard)?;
    expect("fork_guard", "no constructor of the fork crates", guard.constructor.is_empty(), &guard)?;
    expect("fork_guard", "no fork handler but the cells'", guard.atfork == 1, &guard)?;
    let workers = scan(&build(Some("workers"))?)?;
    expect("workers", "the constructor", !workers.constructor.is_empty(), &workers)?;
    expect("workers", "a fork handler beside the cells'", workers.atfork > 1, &workers)
}

/// Fails the lane unless the build with plant `feature` showed `what`.
fn expect(feature: &str, what: &str, held: bool, found: &Findings) -> Lane {
    if held {
        Ok(())
    } else {
        Err(Failure::Step(format!("the build with `{feature}` should show {what}; the scan found {found:?}")))
    }
}

/// Builds `onedep` in release, alone (`-p`, so no other member's features unify into it), and
/// returns its binary's path.
pub(crate) fn build(feature: Option<&str>) -> Result<String, Failure> {
    let mut args = vec!["build", "--release", "--package", "onedep", "--message-format=json-render-diagnostics"];
    if let Some(f) = feature {
        args.extend(["--features", f]);
    }
    let out = Command::new("cargo").args(&args).current_dir(root()?).output()?;
    if !out.status.success() {
        return Err(Failure::Step(format!("cargo {args:?} failed")));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout
        .lines()
        .filter(|l| l.contains(r#""reason":"compiler-artifact""#) && l.contains(r#""name":"onedep""#))
        .find_map(|l| l.split(r#""executable":""#).nth(1).and_then(|rest| rest.split('"').next()))
        .map(str::to_owned)
        .ok_or_else(|| Failure::Step("cargo named no onedep executable".to_owned()))
}

/// Scans one binary.
fn scan(binary: &str) -> Result<Findings, Failure> {
    let mut found = Findings::default();
    let sections = tool("readelf", &["-W", "-S", binary])?;
    found
        .site_table
        .extend(sections.lines().filter(|l| l.contains("linkme_WORLDPORTS_SITE_TABLES")).map(|l| format!("section {}", l.trim())));
    let symbols = tool("nm", &["-C", binary])?;
    found.site_table.extend(
        symbols
            .lines()
            .filter(|l| l.contains("WORLDPORTS_SITE_TABLES") || l.contains("__WORLDPORTS_SITES"))
            .map(|l| format!("symbol {l}")),
    );
    let bytes = fs::read(binary)?;
    // `sites!`'s `worldports-sites[…]` marker is never linked, in any build: the site names are
    // what a linked table would carry.
    for text in SITE_NAMES {
        if bytes.windows(text.len()).any(|w| w == text.as_bytes()) {
            found.site_table.push(format!("text {text:?}"));
        }
    }
    found.fork_code = symbols
        .lines()
        .filter(|l| l.contains("childsafe::") || l.contains("forkserver::"))
        .map(|l| format!("symbol {l}"))
        .collect();
    let constructors = constructors(binary, &sections, &symbols)?;
    found.cells_constructor = constructors.iter().any(|name| name == CELLS_CONSTRUCTOR);
    found.constructor = constructors
        .into_iter()
        .filter(|name| name.contains("childsafe") || name.contains("forkserver"))
        .map(|name| format!("constructor {name}"))
        .collect();
    found.atfork = atfork_calls(binary, &symbols)?;
    Ok(found)
}

/// Returns how many functions of the binary reach `pthread_atfork`: by a direct call or jump,
/// or by an instruction that reads its slot of the global offset table (a call through it, or a
/// load into a register called later). glibc links `pthread_atfork` into the binary itself
/// (`libc_nonshared.a`), so every registration goes through the one function, and the import
/// alone cannot count them.
fn atfork_calls(binary: &str, symbols: &str) -> Result<usize, Failure> {
    let targets: Vec<u64> = symbols
        .lines()
        .filter_map(|l| match l.split_whitespace().collect::<Vec<_>>()[..] {
            [address, _, "pthread_atfork" | "__pthread_atfork"] => hex(address),
            _ => None,
        })
        .collect();
    let slots: Vec<u64> = tool("readelf", &["-W", "-r", binary])?
        .lines()
        .filter_map(|l| {
            let words: Vec<&str> = l.split_whitespace().collect();
            let relative_to_it = words.get(2).is_some_and(|t| t.ends_with("_RELATIVE")) && words.last().and_then(|a| hex(a)).is_some_and(|a| targets.contains(&a));
            (relative_to_it || l.contains("pthread_atfork")).then(|| words.first().and_then(|o| hex(o))).flatten()
        })
        .collect();
    let code = tool("objdump", &["-d", "--no-show-raw-insn", binary])?;
    let mut function = "";
    let mut reaching = BTreeSet::new();
    for line in code.lines() {
        if let Some(name) = line.strip_suffix(">:").and_then(|l| l.split_once(" <")).map(|(_, n)| n) {
            function = name;
            continue;
        }
        let mut words = line.split_whitespace().skip(1);
        let direct = matches!(words.next(), Some("call" | "jmp")) && words.next().and_then(hex).is_some_and(|a| targets.contains(&a));
        let through_slot = line.split_once('#').and_then(|(_, c)| c.split_whitespace().next()).and_then(hex).is_some_and(|a| slots.contains(&a));
        if (direct || through_slot) && !function.ends_with("pthread_atfork") {
            reaching.insert(function);
        }
    }
    Ok(reaching.len())
}

/// Returns the name of each function in the binary's `.init_array`, the constructors the loader
/// runs before `main`. A position-independent binary fills the array by relative relocations,
/// whose addends are the functions' addresses.
fn constructors(binary: &str, sections: &str, symbols: &str) -> Result<Vec<String>, Failure> {
    let Some((start, size)) = sections.lines().find_map(|l| {
        let words: Vec<&str> = l.split_whitespace().collect();
        let at = words.iter().position(|w| *w == ".init_array")?;
        Some((hex(words.get(at + 2)?)?, hex(words.get(at + 4)?)?))
    }) else {
        return Ok(vec![]);
    };
    let by_address: HashMap<u64, &str> = symbols
        .lines()
        .filter_map(|l| {
            let (address, rest) = l.split_once(' ')?;
            let (_, name) = rest.split_once(' ')?;
            Some((hex(address)?, name))
        })
        .collect();
    let relocations = tool("readelf", &["-W", "-r", binary])?;
    Ok(relocations
        .lines()
        .filter_map(|l| {
            let words: Vec<&str> = l.split_whitespace().collect();
            let offset = hex(words.first()?)?;
            let relative = words.get(2).is_some_and(|t| t.ends_with("_RELATIVE"));
            ((start..start + size).contains(&offset) && relative).then(|| hex(words.last()?)).flatten()
        })
        .map(|address| by_address.get(&address).map_or_else(|| format!("{address:#x}"), |n| (*n).to_owned()))
        .collect())
}

fn hex(word: &str) -> Option<u64> {
    u64::from_str_radix(word.trim_start_matches("0x"), 16).ok()
}

/// Runs a binutils tool and returns what it printed.
pub(crate) fn tool(name: &str, args: &[&str]) -> Result<String, Failure> {
    let out = Command::new(name).args(args).output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(Failure::Step(format!("{name} {args:?}: {}", String::from_utf8_lossy(&out.stderr))))
    }
}
