//! The `world-scan` lane: early warnings that code bound to a world reads something behind it.
//!
//! Three scans, by what a path names: a directory or a `.rs` file is read as source, an `.rlib`
//! by the symbols it leaves undefined, and any other file as a program, by its instructions and
//! the shared libraries it loads. Each refuses what no list allows. None is a proof: a path built
//! by a macro of another crate, or a library opened at run time, is seen by no scan.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use proc_macro2::{Delimiter, TokenStream, TokenTree};

use crate::{
    Failure, Lane,
    release_scan::{self, tool},
    root,
};

/// The modules whose every path is an ambient input, unless [`PURE`] names it.
const AMBIENT: &[&str] = &[
    "std::env",
    "std::fs",
    "std::net",
    "std::os::unix::net",
    "std::os::unix::process",
    "std::process",
    "std::io::stdin",
    "std::io::Stdin",
    "std::io::IsTerminal",
    "std::thread",
    "std::time",
    "std::sync::Once",
    "std::sync::OnceLock",
    "std::sync::LazyLock",
    "std::sync::mpsc",
    "std::hash::RandomState",
    "std::collections::hash_map::RandomState",
    "std::arch",
    "std::is_x86_feature_detected",
    "libc",
    "tokio::fs",
    "tokio::io::stdin",
    "tokio::net",
    "tokio::process",
    "tokio::signal",
    "tokio::task::spawn_blocking",
    "tokio::time",
    "nix",
    "rustix",
];

/// What an ambient module holds that reads nothing: a path here, or below one, is allowed.
const PURE: &[&str] = &[
    "std::time::Duration",
    "std::time::TryFromFloatSecsError",
    "std::env::consts",
    "std::env::join_paths",
    "std::env::split_paths",
    "std::fs::FileType",
    "std::fs::Metadata",
    "std::fs::Permissions",
    "std::process::ExitCode",
    "std::process::ExitStatus",
    "std::process::Termination",
    "std::thread::LocalKey",
    "std::thread::AccessError",
    "std::thread::panicking",
    "std::thread::Result",
    "std::net::IpAddr",
    "std::net::Ipv4Addr",
    "std::net::Ipv6Addr",
    "std::net::SocketAddr",
    "std::net::SocketAddrV4",
    "std::net::SocketAddrV6",
    "std::net::AddrParseError",
    "std::net::ip_addr",
    "std::net::socket_addr",
    "std::net::parser",
    "std::net::Shutdown",
    "std::arch::x86_64::_mm_pause",
    "std::arch::x86_64::_mm_prefetch",
    "std::arch::x86_64::_mm_sfence",
    "std::arch::x86_64::_mm_lfence",
    "std::arch::x86_64::_mm_mfence",
];

/// The C symbols a crate may leave undefined: the compiler's own calls, which read no input.
const PURE_SYMBOLS: &[&str] = &[
    "memcpy",
    "memmove",
    "memset",
    "memcmp",
    "bcmp",
    "strlen",
    "rust_eh_personality",
    "_Unwind_Resume",
    "_GLOBAL_OFFSET_TABLE_",
    "__tls_get_addr",
    "__stack_chk_fail",
    "__cxa_thread_atexit_impl",
];

/// The instructions that read the processor's state or enter the kernel.
const INSTRUCTIONS: &[&str] = &[
    "syscall", "sysenter", "rdrand", "rdseed", "rdtsc", "rdtscp", "rdpid", "rdpmc", "rdpru", "tpause", "umwait", "cpuid", "xgetbv", "svc",
];

/// The registers whose `mrs` is such a read, on `AArch64`.
const REGISTERS: &[&str] = &["cntvct_el0", "cntpct_el0", "pmccntr_el0", "rndr", "rndrrs"];

/// The functions whose instructions are known, by how their path starts.
const FUNCTIONS: &[(&str, &str)] = &[
    ("worldports_host::", "the calls the world announces"),
    ("std_detect::", "a processor fact, the same on every run on one machine"),
];

/// The libraries a program may load: the C runtime, whose calls the world's parts make.
const LIBRARIES: &[&str] = &["linux-vdso", "libc", "libm", "libgcc_s", "ld-linux-x86-64", "ld-linux-aarch64", "libdl", "libpthread", "librt"];

/// Scans each of `paths`, and fails with what they read behind the world.
pub(crate) fn world_scan(paths: &[String]) -> Lane {
    if paths.is_empty() {
        return Err(Failure::Step("name what to scan: a source directory, an .rlib or a program".to_owned()));
    }
    let mut found = Vec::new();
    for path in paths {
        let file = Path::new(path);
        match file.extension().and_then(|e| e.to_str()) {
            _ if file.is_dir() => directory(file, &mut found)?,
            Some("rs") => found.extend(source(path, &fs::read_to_string(file)?)),
            Some("rlib") => found.extend(undefined(&tool("nm", &["-u", "-C", path])?).map(|what| format!("{path}: {what}"))),
            _ => found.extend(program(path)?),
        }
    }
    if found.is_empty() {
        Ok(())
    } else {
        Err(Failure::Step(format!(
            "{} reads behind the world (the doors are in world-lint.toml; code outside it says so with `#[expect(clippy::disallowed_methods, reason = \"outside the world: ..\")]`):\n  {}",
            found.len(),
            found.join("\n  ")
        )))
    }
}

/// Scans a program that reads nothing behind its world, source and release build: the lane must
/// find nothing there.
pub(crate) fn clean_fixture() -> Lane {
    let source = root()?.join("tests/world/fixtures/onedep/src");
    world_scan(&[source.to_string_lossy().into_owned(), release_scan::build(None)?])
}

/// Scans every source file under `dir`, build output and hidden directories aside.
fn directory(dir: &Path, found: &mut Vec<String>) -> Lane {
    let mut entries = fs::read_dir(dir)?.map(|e| e.map(|e| e.path())).collect::<Result<Vec<_>, _>>()?;
    entries.sort();
    for path in entries {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if path.is_dir() {
            if name != "target" && !name.starts_with('.') {
                directory(&path, found)?;
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.extend(source(&path.to_string_lossy(), &fs::read_to_string(&path)?));
        }
    }
    Ok(())
}

/// What the source `text` at `path` reads behind the world, a line each.
fn source(path: &str, text: &str) -> Vec<String> {
    let tokens: TokenStream = match text.parse() {
        Ok(tokens) => tokens,
        Err(e) => return vec![format!("{path}: not read as Rust: {e}")],
    };
    let mut scan = SourceScan::default();
    // The names `use` brings in, wherever in the file, before the paths that start with one.
    scan.walk(tokens.clone(), Pass::Uses);
    scan.walk(tokens, Pass::Paths);
    scan.found.into_iter().map(|((line, _), what)| format!("{path}:{line}: {what}")).collect()
}

/// What a walk over a file's tokens is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    Uses,
    Paths,
}

/// The scan of one file. It reads tokens and not a syntax tree, so a path inside a macro's
/// arguments (`println!("{:?}", std::env::args())`) is seen too.
#[derive(Default)]
struct SourceScan {
    /// What each name a `use` brings in stands for.
    uses: BTreeMap<String, String>,
    /// Each finding, by its line and text, once.
    found: BTreeMap<(usize, String), String>,
}

impl SourceScan {
    fn walk(&mut self, tokens: TokenStream, pass: Pass) {
        let tokens: Vec<TokenTree> = tokens.into_iter().collect();
        let mut at = 0;
        // Whether the item being read is a test's, or says it is outside the world.
        let mut exempt = false;
        while let Some(token) = tokens.get(at) {
            let next = tokens.get(at + 1);
            match token {
                TokenTree::Punct(p) if p.as_char() == '#' => {
                    let inner = matches!(next, Some(TokenTree::Punct(p)) if p.as_char() == '!');
                    let Some(TokenTree::Group(attribute)) = tokens.get(at + 1 + usize::from(inner)) else {
                        at += 1;
                        continue;
                    };
                    let written = attribute.stream().to_string().replace(' ', "");
                    let exempts = is_exempt(&written);
                    if inner && exempts {
                        return;
                    }
                    exempt |= exempts;
                    if pass == Pass::Paths && !exempt && (written.starts_with("link(") || written.starts_with("unsafe(link(")) {
                        self.find(token, "a `#[link]` attribute: a library's calls are behind the world");
                    }
                    at += 2 + usize::from(inner);
                }
                TokenTree::Ident(word) if word == "use" && !exempt => {
                    let end = tokens[at..].iter().position(is_semicolon).map_or(tokens.len(), |n| at + n);
                    self.import(&tokens[at + 1..end], "", pass);
                    at = end;
                }
                TokenTree::Ident(word) if word == "use" => at += 1,
                TokenTree::Ident(word) if word == "extern" => {
                    let abi = usize::from(matches!(next, Some(TokenTree::Literal(_))));
                    if matches!(tokens.get(at + 1 + abi), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Brace) {
                        if pass == Pass::Paths && !exempt {
                            self.find(token, "an `extern` block: a foreign function's calls are behind the world");
                        }
                        exempt = false;
                        at += 2 + abi;
                    } else {
                        at += 1;
                    }
                }
                TokenTree::Ident(_) => {
                    let (path, after) = path_at(&tokens, at);
                    let field = at > 0 && matches!(&tokens[at - 1], TokenTree::Punct(p) if p.as_char() == '.');
                    if pass == Pass::Paths && !exempt && !field {
                        self.path(token, &path, matches!(tokens.get(after), Some(TokenTree::Punct(p)) if p.as_char() == '!'));
                    }
                    at = after;
                }
                TokenTree::Group(group) => {
                    if !exempt {
                        self.walk(group.stream(), pass);
                    }
                    exempt &= group.delimiter() != Delimiter::Brace;
                    at += 1;
                }
                _ => {
                    exempt &= !is_semicolon(token);
                    at += 1;
                }
            }
        }
    }

    /// Reads one `use` tree, below the path `above`.
    fn import(&mut self, tree: &[TokenTree], above: &str, pass: Pass) {
        // `::std::env` is `std::env`.
        let start = tree.iter().position(|t| !matches!(t, TokenTree::Punct(p) if p.as_char() == ':')).unwrap_or(tree.len());
        let Some(first) = tree.get(start) else { return };
        let (path, after) = path_at(tree, start);
        let full = if above.is_empty() { path } else { join(above, &path) };
        match tree.get(after) {
            Some(TokenTree::Group(list)) => {
                let list: Vec<TokenTree> = list.stream().into_iter().collect();
                let above = full;
                for one in list.split(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ',')) {
                    self.import(one, &above, pass);
                }
            }
            // A glob brings in names this scan cannot follow, so the module itself is judged.
            Some(TokenTree::Punct(star)) if star.as_char() == '*' => {
                if pass == Pass::Paths {
                    self.path(first, &full, false);
                }
            }
            renamed => {
                let full = full.trim_end_matches("::self").to_owned();
                let name = match (renamed, tree.get(after + 1)) {
                    (Some(TokenTree::Ident(word)), Some(TokenTree::Ident(name))) if word == "as" => name.to_string(),
                    _ => full.rsplit("::").next().unwrap_or_default().to_owned(),
                };
                if pass == Pass::Uses {
                    self.uses.insert(name, full);
                } else if !AMBIENT.contains(&normal(&full).as_str()) {
                    // A module brought in by name is judged where its name is used.
                    self.path(first, &full, false);
                }
            }
        }
    }

    /// Judges the path `written` at `token`.
    fn path(&mut self, token: &TokenTree, written: &str, is_macro: bool) {
        let (first, rest) = written.split_once("::").map_or((written, ""), |(first, rest)| (first, rest));
        if is_macro && ["asm", "global_asm", "naked_asm"].contains(&written.rsplit("::").next().unwrap_or_default()) {
            self.find(token, "inline assembly: what it reads is behind the world");
            return;
        }
        let full = normal(&self.uses.get(first).map_or_else(|| written.to_owned(), |base| join(base, rest)));
        // A bare word that no `use` brought in is a local name, whatever crate shares it.
        if rest.is_empty() && !self.uses.contains_key(first) && !full.contains("::") {
            return;
        }
        if is_ambient(&full) {
            self.find(token, &format!("`{full}`"));
        }
    }

    fn find(&mut self, token: &TokenTree, what: &str) {
        self.found.insert((token.span().start().line, what.to_owned()), what.to_owned());
    }
}

/// Whether the attribute `written` takes its item out of the scan: a test's, or one the lint list
/// lets say that it is outside the world.
fn is_exempt(written: &str) -> bool {
    written.starts_with("cfg(test") || written.starts_with("cfg(all(test") || written == "test" || written.starts_with("expect(") && written.contains("clippy::disallowed_")
}

fn is_semicolon(token: &TokenTree) -> bool {
    matches!(token, TokenTree::Punct(p) if p.as_char() == ';')
}

/// Reads the path whose first segment is at `at`, and returns it with the place after it.
fn path_at(tokens: &[TokenTree], at: usize) -> (String, usize) {
    let mut path = tokens[at].to_string();
    let mut at = at + 1;
    let colon = |n: usize| matches!(tokens.get(n), Some(TokenTree::Punct(p)) if p.as_char() == ':');
    while colon(at) && colon(at + 1) {
        at += 2;
        let Some(TokenTree::Ident(segment)) = tokens.get(at) else { break };
        path.push_str("::");
        path.push_str(&segment.to_string());
        at += 1;
    }
    (path, at)
}

fn join(base: &str, rest: &str) -> String {
    if rest.is_empty() { base.to_owned() } else { format!("{base}::{rest}") }
}

/// `path` as the lists write it: `core` and `alloc` are read through `std`.
fn normal(path: &str) -> String {
    let path = path.trim_start_matches("r#");
    ["core::", "alloc::"]
        .iter()
        .find_map(|root| path.strip_prefix(root))
        .map_or_else(|| path.to_owned(), |rest| format!("std::{rest}"))
}

/// Whether `path` is `module`, or is below it.
fn is_below(path: &str, module: &str) -> bool {
    path.strip_prefix(module).is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
}

fn is_ambient(path: &str) -> bool {
    AMBIENT.iter().any(|module| is_below(path, module)) && !PURE.iter().any(|pure| is_below(path, pure))
}

/// What the undefined symbols of `listing` (`nm -u -C`) read behind the world, each once.
fn undefined(listing: &str) -> impl Iterator<Item = String> {
    let symbols: BTreeSet<&str> = listing.lines().filter_map(|l| l.trim().strip_prefix("U ").or_else(|| l.trim().strip_prefix("w "))).collect();
    let judged = symbols.into_iter().filter(|symbol| {
        // A Rust function's path may start with the type it is on: `<std::fs::File>::open`.
        let path = symbol.trim_start_matches(['<', '&']);
        if symbol.contains("::") {
            is_ambient(&normal(path.split(['<', '>', ' ']).next().unwrap_or_default()))
        } else {
            let c = symbol.split('@').next().unwrap_or_default();
            !c.starts_with("__rust") && !c.starts_with("_R") && !c.starts_with("anon.") && !PURE_SYMBOLS.contains(&c)
        }
    });
    judged.map(|symbol| format!("calls `{symbol}`")).collect::<Vec<_>>().into_iter()
}

/// What the program at `path` reads behind the world: an instruction in a function not listed,
/// and a library it loads that is not the C runtime's.
fn program(path: &str) -> Result<Vec<String>, Failure> {
    let mut found = BTreeSet::new();
    let code = tool("objdump", &["-d", "-C", "--no-show-raw-insn", path])?;
    let sites = instructions(&code);
    // The debug info names the function a body was inlined from, where the symbol is the caller's.
    for chunk in sites.chunks(256) {
        let mut args = vec!["-a", "-i", "-f", "-C", "-e", path];
        args.extend(chunk.iter().map(|site| site.address.as_str()));
        let frames = frames(&tool("addr2line", &args)?);
        for (n, site) in chunk.iter().enumerate() {
            let inlined = frames.get(n).map(Vec::as_slice).unwrap_or_default();
            let source = inlined.iter().map(String::as_str).chain([site.function.as_str()]);
            // The intrinsic's own frame (`_rdtsc`) is not who reads.
            let mut callers = source.filter(|f| *f != "??" && !f.trim_start_matches('<').starts_with("core::core_arch::"));
            if callers.clone().any(is_known) {
                continue;
            }
            let reader = callers
                .next()
                .map_or_else(|| format!("`{}`, not inlined: a release build names its caller", site.function), |function| format!("`{function}`"));
            found.insert(format!("{path}: `{}` in {reader}", site.instruction));
        }
    }
    for line in tool("ldd", &[path])?.lines() {
        let file = line.split_whitespace().next().unwrap_or_default();
        let name = file.rsplit('/').next().unwrap_or(file);
        let stem = name.split(".so").next().unwrap_or(name);
        if name.contains(".so") && !LIBRARIES.contains(&stem) {
            found.insert(format!("{path}: loads `{name}`, whose calls are behind the world"));
        }
    }
    Ok(found.into_iter().collect())
}

/// Whether `function`'s instructions are known ([`FUNCTIONS`]).
fn is_known(function: &str) -> bool {
    FUNCTIONS.iter().any(|(start, _)| function.trim_start_matches(['<', '&']).starts_with(start))
}

/// One instruction the scan reads.
#[derive(Debug, PartialEq, Eq)]
struct Site {
    address: String,
    instruction: String,
    /// The symbol it is under.
    function: String,
}

/// The instructions of `code` (`objdump -d -C`) that read the processor's state or enter the
/// kernel.
fn instructions(code: &str) -> Vec<Site> {
    let (mut function, mut sites) = ("", Vec::new());
    for line in code.lines() {
        if let Some(name) = line.strip_suffix(">:").and_then(|l| l.split_once(" <")).map(|(_, name)| name) {
            function = name;
            continue;
        }
        let Some((address, written)) = line.split_once(':') else { continue };
        let mut words = written.split_whitespace();
        let Some(mnemonic) = words.next() else { continue };
        let operands = words.collect::<Vec<_>>().join(" ");
        let reads = INSTRUCTIONS.contains(&mnemonic) || mnemonic == "int" && operands.starts_with("$0x80") || mnemonic == "mrs" && REGISTERS.iter().any(|r| operands.to_lowercase().ends_with(r));
        if reads {
            sites.push(Site {
                address: format!("0x{}", address.trim()),
                instruction: mnemonic.to_owned(),
                function: function.to_owned(),
            });
        }
    }
    sites
}

/// The function names of each address in `said` (`addr2line -a -i -f`), the innermost first.
fn frames(said: &str) -> Vec<Vec<String>> {
    let mut all: Vec<Vec<String>> = Vec::new();
    let mut lines = said.lines();
    while let Some(line) = lines.next() {
        if line.starts_with("0x") {
            all.push(Vec::new());
        } else if let Some(frames) = all.last_mut() {
            frames.push(line.to_owned());
            // The file and the line of the same frame.
            lines.next();
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::{frames, instructions, is_known, source, undefined};

    fn found(text: &str) -> Vec<String> {
        source("f.rs", text)
    }

    #[test]
    fn a_path_is_found_however_it_is_reached() {
        for text in [
            "fn f() { std::env::args(); }",
            "fn f() { ::std::env::args(); }",
            "use std::env; fn f() { env::args(); }",
            "use std::env::args; fn f() {}",
            "use std::{env as e, io}; fn f() { e::args(); }",
            "use std::env::{self, consts}; fn f() { env::args(); }",
            "use std::env::*;",
            "fn f() { println!(\"{:?}\", std::env::args()); }",
            "fn f() { let t = std::time::Instant::now(); }",
            "use core::arch::x86_64::_rdtsc;",
            "fn f() { unsafe { libc::getpid() }; }",
            "fn f() { let at = tokio::time::Instant::now(); }",
        ] {
            assert_eq!(found(text).len(), 1, "{text}: {:?}", found(text));
        }
        assert_eq!(found("\nfn f() {\n std::process::id();\n}"), ["f.rs:3: `std::process::id`"]);
    }

    #[test]
    fn what_reads_nothing_and_what_is_outside_the_world_pass() {
        for text in [
            "use std::{time::Duration, process::ExitCode, net::{IpAddr, SocketAddr}};",
            "use std::env; const OS: &str = env::consts::OS;",
            "fn f(w: &W) { w.env().args_os(); let libc = 1; libc + 1; self.fs.read(p); }",
            "use crate::env; fn f() { env::args(); }",
            "#[cfg(test)] mod tests { fn f() { std::env::args(); } }",
            "#[test] fn f() { std::env::args(); }",
            "#[expect(clippy::disallowed_methods, reason = \"outside the world: a tool\")] fn f() { std::env::args(); }",
            "#[cfg(test)] use std::env::args; fn f() {}",
            "extern crate alloc; pub extern \"C\" fn f() {}",
        ] {
            assert_eq!(found(text), Vec::<String>::new(), "{text}");
        }
        assert_eq!(found("#[cfg(test)] mod tests {} fn f() { std::env::args(); }").len(), 1, "what follows a test is read");
    }

    #[test]
    fn foreign_code_and_assembly_are_found() {
        assert_eq!(found("unsafe extern \"C\" { fn getpid() -> i32; }").len(), 1);
        assert_eq!(found("#[link(name = \"quotes\")] unsafe extern \"C\" {}").len(), 2);
        assert_eq!(found("use core::arch::asm; fn f() { unsafe { asm!(\"rdtsc\") } }").len(), 2, "the import and the use");
    }

    #[test]
    fn an_undefined_symbol_is_judged_by_its_path_or_its_name() {
        let listing = "a.o:\n                 U memcpy\n                 U getpid\n                 U std::env::args\n                 U std::time::Duration::from_secs\n                 U <std::fs::File>::open\n                 U core::panicking::panic\n";
        let found: Vec<_> = undefined(listing).collect();
        assert_eq!(found, ["calls `<std::fs::File>::open`", "calls `getpid`", "calls `std::env::args`"]);
    }

    #[test]
    fn an_instruction_is_found_under_its_function() {
        let code = "0000000000001000 <spx::quote>:\n    1000:\tpush   %rbp\n    1001:\trdtsc\n    1003:\tint    $0x80\n    1005:\tint3\n\n0000000000002000 <spx::tick>:\n    2000:\tmrs\tx0, cntvct_el0\n    2004:\tmrs\tx0, tpidr_el0\n";
        let sites: Vec<_> = instructions(code).into_iter().map(|s| (s.address, s.instruction, s.function)).collect();
        let want = [("0x1001", "rdtsc", "spx::quote"), ("0x1003", "int", "spx::quote"), ("0x2000", "mrs", "spx::tick")];
        assert_eq!(sites, want.map(|(a, i, f)| (a.to_owned(), i.to_owned(), f.to_owned())));
    }

    #[test]
    fn an_inlined_body_is_its_own_functions() {
        let said = "0x0000000000001001\ncore::core_arch::x86::rdtsc::_rdtsc\n/r/rdtsc.rs:26\nworldports_host::clock::ticks\n/w/clock.rs:9\nspx::quote\n/s/q.rs:4\n0x0000000000001003\n??\n??:0\n";
        let frames = frames(said);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].len(), 3);
        assert!(is_known(&frames[0][1]) && !is_known(&frames[0][2]));
        assert_eq!(frames[1], ["??"]);
    }
}
