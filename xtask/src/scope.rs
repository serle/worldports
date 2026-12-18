//! The `scope` lane: worldports covers the operating system as a process sees it, which is the
//! kernel's interfaces and the C runtime, and knows no other library. The lane reads the
//! manifests, the lock file and the sources, and refuses what would teach the crates one:
//!
//! - a dependency that is not on [`DEPENDENCIES`], a binding crate (`*-sys`) anywhere in the lock
//!   file, and a package anywhere in the tree that declares a native library it links;
//! - a `#[link]` attribute, a foreign function or static the C library does not define (asked
//!   of the C library the lane runs on), a build script's link directive, a manifest's `links`,
//!   and a C source outside the test fixtures;
//! - in source that is not a test's, a literal that names a shared library other than the C
//!   runtime's.
//!
//! Each list below gives a reason per entry, and an entry nothing uses fails the lane.

use std::{collections::BTreeSet, ffi::CString, fs, path::Path, process::Command};

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use worldports::{Loader, World};
use worldports_host::Host;

use crate::{Failure, Lane, root};

/// What is allowed, and why.
type Allowed = (&'static str, &'static str);

/// Every crate a manifest of this repository may name as a dependency of any kind.
pub(crate) const DEPENDENCIES: &[Allowed] = &[
    ("libc", "the C library's own declarations"),
    ("worldports", "this repository's contract"),
    ("worldports-host", "this repository's implementation"),
    ("worldports-macros", "this repository's proc macro"),
    ("outside", "this repository's fixture: a world built from the contract alone"),
    ("thiserror", "derives the error types: Rust only"),
    ("serde", "optional derives for the contract's value types: Rust only"),
    ("linkme", "the site tables, gathered in a link section: a linker's feature, no library"),
    ("childsafe", "fork detection over the C library's `pthread_atfork`: Rust only"),
    ("forkserver", "the workers' fork server over the kernel's `clone3`: Rust only"),
    ("tokio", "the optional `TokioClock`, and a runtime for its tests: Rust only"),
    ("loom", "the model checker of the unit tests: Rust only"),
    ("proc-macro2", "the proc macro's tokens, and this lane's: Rust only"),
    ("quote", "the proc macro's and the generators' output: Rust only"),
    ("syn", "the proc macro's and the generators' parser: Rust only"),
    ("serde_json", "the tests' reading of serialized values: Rust only"),
    ("trybuild", "the compile-fail tests: Rust only"),
];

/// The binding crates (`*-sys`) the lock file may hold.
pub(crate) const BINDINGS: &[Allowed] = &[(
    "windows-sys",
    "Windows' own interface, which dependencies name for a target these crates refuse to build for: never compiled here",
)];

/// The native libraries a package of the dependency tree may declare it links (`links`).
pub(crate) const LINKS: &[Allowed] = &[(
    "childsafe",
    "no library: the crate declares `links` so that a program holds one copy of it, and its build script links nothing",
)];

/// The link directives a build script may print, as `<path>: <directive>`.
pub(crate) const DIRECTIVES: &[Allowed] = &[(
    "tests/world/world-tests/build.rs: rustc-link-search",
    "the directory of the toy C libraries it builds for the loader's tests, so the dynamic linker finds each by its soname",
)];

/// The foreign functions source may declare that the C library's shared object does not export.
pub(crate) const FOREIGN: &[Allowed] = &[(
    "pthread_atfork",
    "the C library's: glibc links it into each program from its static part, so its shared object exports no such symbol",
)];

/// The one directory that may hold C sources: the toy libraries the loader's tests load.
pub(crate) const TOYS: &str = "tests/world/world-tests/toys/";

/// The shared objects of the C runtime and the kernel's own, which source may name.
const C_RUNTIME: &[&str] = &[
    "libc.so.6",
    "libm.so.6",
    "libdl.so.2",
    "libpthread.so.0",
    "librt.so.1",
    "libanl.so.1",
    "ld-linux-x86-64.so.2",
    "ld-linux-aarch64.so.1",
    "linux-vdso.so.1",
];

/// The names source may hold that look like a library's and are no library.
pub(crate) const NO_LIBRARY: &[Allowed] = &[
    (
        "libworldports-conformance-none.so.9",
        "a name no library has: the case checks that a set with a missing member is refused",
    ),
    ("libworldports-conformance-first.so.9", "a name no library has: the member listed before the missing one"),
];

/// The allowances a run used, so that one nothing uses can be refused.
pub(crate) type Used = BTreeSet<&'static str>;

/// Looks `name` up in `list`, and notes the entry as used.
fn allowed(list: &'static [Allowed], name: &str, used: &mut Used) -> bool {
    list.iter().find(|(entry, _)| *entry == name).map(|(entry, _)| used.insert(entry)).is_some()
}

/// Whether `name` is a binding crate's by the convention of its name.
fn is_binding(name: &str) -> bool {
    name.ends_with("-sys") || name.ends_with("_sys")
}

/// The dependencies of the manifest `text` that are not allowed, and its `links` key if it has
/// one. A dependency is read from every table of dependencies: normal, build, dev, a target's
/// and the workspace's.
pub(crate) fn manifest(path: &str, text: &str, used: &mut Used) -> Vec<String> {
    let mut refused = Vec::new();
    let mut check = |name: &str, refused: &mut Vec<String>| {
        let name = name.trim().trim_matches(['"', '\'']);
        if name.is_empty() || allowed(DEPENDENCIES, name, used) {
        } else if is_binding(name) {
            refused.push(format!("{path}: `{name}` is a binding crate of a library, and worldports knows only the C library"));
        } else {
            refused.push(format!("{path}: dependency `{name}` is not on the lane's list (add it with what it is, if it binds no library)"));
        }
    };
    let (mut section, mut depth) = (String::new(), 0_i32);
    for line in text.lines().map(str::trim).filter(|line| !line.starts_with('#')) {
        if depth == 0 && line.starts_with('[') {
            section = line.trim_matches(['[', ']']).to_owned();
            // `[dependencies.name]`, in any of its tables.
            if let Some((_, name)) = section.rsplit_once("dependencies.") {
                check(name, &mut refused);
            }
            continue;
        }
        let (key, value) = line.split_once('=').unwrap_or((line, ""));
        if depth == 0 && section.ends_with("dependencies") {
            check(key.split('.').next().unwrap_or(key), &mut refused);
        }
        // A dependency under another name: `fast = { package = "name" }`, or `package = "name"`
        // in a dependency's own table.
        let renamed = if key.trim() == "package" {
            Some(value)
        } else {
            value.split_once("package").map(|(_, rest)| rest)
        };
        if section.contains("dependencies")
            && let Some(name) = renamed.and_then(|rest| rest.split('"').nth(1))
        {
            check(name, &mut refused);
        }
        if depth == 0 && section == "package" && key.trim() == "links" {
            refused.push(format!("{path}: the package declares a native library it links (`links ={value}`)"));
        }
        // A value written over several lines holds no dependency's name.
        depth += line.chars().map(|c| i32::from(matches!(c, '[' | '{')) - i32::from(matches!(c, ']' | '}'))).sum::<i32>();
    }
    refused
}

/// The binding crates the lock file `text` holds that are not allowed.
pub(crate) fn lock(path: &str, text: &str, used: &mut Used) -> Vec<String> {
    let names = text.lines().filter_map(|line| line.strip_prefix("name = \"")).filter_map(|rest| rest.strip_suffix('"'));
    names
        .filter(|name| is_binding(name) && !allowed(BINDINGS, name, used))
        .map(|name| format!("{path}: `{name}` is a binding crate of a library, in the tree of dependencies"))
        .collect()
}

/// The native libraries the packages of `metadata` (cargo's, as JSON) declare they link that are
/// not allowed.
pub(crate) fn links(metadata: &str, used: &mut Used) -> Vec<String> {
    let declared = metadata.split("\"links\":\"").skip(1).filter_map(|rest| rest.split('"').next());
    declared
        .filter(|library| !allowed(LINKS, library, used))
        .map(|library| format!("a package in the tree of dependencies links the native library `{library}`"))
        .collect()
}

/// The link directives the build script `text` prints that are not allowed.
pub(crate) fn build_script(path: &str, text: &str, used: &mut Used) -> Vec<String> {
    let directives = ["rustc-link-lib", "rustc-link-search", "rustc-link-arg", "rustc-cdylib-link-arg", "rustc-flags"];
    directives
        .iter()
        .filter(|directive| text.contains(*directive) && !allowed(DIRECTIVES, &format!("{path}: {directive}"), used))
        .map(|directive| format!("{path}: the build script prints `{directive}`, which links a library or searches for one"))
        .collect()
}

/// What one source file holds that the rule reads.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Source {
    /// Each `#[link(..)]` attribute, as written.
    pub(crate) link_attributes: Vec<String>,
    /// Each function and static declared in a foreign block, by the name it links as.
    pub(crate) foreign: Vec<String>,
    /// Each literal outside test code and attributes that names a shared object.
    pub(crate) sonames: Vec<String>,
}

impl Source {
    /// Reads `text`, a Rust source file. Docs are attributes, so a library named in one as an
    /// example is not read.
    pub(crate) fn read(text: &str) -> Result<Self, String> {
        let tokens: TokenStream = text.parse().map_err(|e| format!("not read as Rust: {e}"))?;
        let mut source = Self::default();
        source.walk(tokens, false);
        Ok(source)
    }

    /// Walks `tokens`; `test` is whether they are inside an item under `#[cfg(test)]`.
    fn walk(&mut self, tokens: TokenStream, mut test: bool) {
        let mut tokens = tokens.into_iter().peekable();
        // Whether the item being read is under `#[cfg(test)]`: until its body or its `;`. A
        // field or a statement so marked hides what follows it up to there, which errs towards
        // reading less of a test.
        let mut test_item = false;
        while let Some(token) = tokens.next() {
            match token {
                TokenTree::Punct(hash) if hash.as_char() == '#' => {
                    let inner = tokens.next_if(|next| matches!(next, TokenTree::Punct(bang) if bang.as_char() == '!')).is_some();
                    let Some(TokenTree::Group(attribute)) = tokens.next() else { continue };
                    let attribute = attribute.stream().to_string().replace(' ', "");
                    if attribute.starts_with("link(") {
                        self.link_attributes.push(format!("#[{attribute}]"));
                    }
                    let for_tests = attribute.starts_with("cfg(test") || attribute.starts_with("cfg(all(test");
                    test |= for_tests && inner;
                    test_item |= for_tests && !inner;
                }
                TokenTree::Ident(word) if word == "extern" => {
                    let _abi = tokens.next_if(|next| matches!(next, TokenTree::Literal(_)));
                    if let Some(TokenTree::Group(block)) = tokens.next_if(|next| matches!(next, TokenTree::Group(group) if group.delimiter() == Delimiter::Brace)) {
                        self.declared(block.stream());
                        test_item = false;
                    }
                }
                TokenTree::Group(group) => {
                    self.walk(group.stream(), test || test_item);
                    test_item &= group.delimiter() != Delimiter::Brace;
                }
                TokenTree::Punct(end) if end.as_char() == ';' => test_item = false,
                TokenTree::Literal(literal) if !(test || test_item) => self.sonames.extend(soname(&literal.to_string())),
                _ => {}
            }
        }
    }

    /// Reads a foreign block's items: each `fn` and `static`, by its `link_name` if it has one.
    fn declared(&mut self, block: TokenStream) {
        let mut tokens = block.into_iter().peekable();
        let mut link_name = None;
        while let Some(token) = tokens.next() {
            match token {
                TokenTree::Punct(hash) if hash.as_char() == '#' => {
                    let Some(TokenTree::Group(attribute)) = tokens.next() else { continue };
                    let attribute = attribute.stream().to_string().replace(' ', "");
                    if attribute.starts_with("link(") {
                        self.link_attributes.push(format!("#[{attribute}]"));
                    }
                    if let Some(name) = attribute.strip_prefix("link_name=") {
                        link_name = Some(name.trim_matches('"').to_owned());
                    }
                }
                TokenTree::Ident(word) if word == "fn" || word == "static" => {
                    let _mutable = tokens.next_if(|next| matches!(next, TokenTree::Ident(word) if word == "mut"));
                    if let Some(TokenTree::Ident(name)) = tokens.next_if(|next| matches!(next, TokenTree::Ident(_))) {
                        self.foreign.push(link_name.take().unwrap_or_else(|| name.to_string()));
                    }
                }
                _ => {}
            }
        }
    }
}

/// The shared object the literal `written` names, if it names one: a string with no space in it
/// whose last path segment ends in `.so` or holds `.so.` (`libquotes.so.1`).
fn soname(written: &str) -> Option<String> {
    let (start, end) = (written.find('"')?, written.rfind('"')?);
    let value = written.get(start + 1..end)?;
    let file = value.rsplit('/').next()?;
    let named = !value.contains(char::is_whitespace) && !file.starts_with('.') && (file.ends_with(".so") || file.contains(".so."));
    named.then(|| file.to_owned())
}

/// Whether the C library defines the symbol `name`: asked of the C library this lane runs on,
/// through the loader of the reference world.
pub(crate) fn c_library_defines(name: &str) -> bool {
    let loader = Host.loader();
    let Some(c_library) = loader.in_process(c"libc.so.6") else { return false };
    CString::new(name).is_ok_and(|name| loader.symbol(c_library, &name).is_some())
}

/// What the source file `text` at `path` holds against the rule. `tests` is whether the file is
/// a test's or a fixture's, whose literals may name any library.
pub(crate) fn source(path: &str, text: &str, tests: bool, used: &mut Used) -> Vec<String> {
    let found = match Source::read(text) {
        Ok(found) => found,
        Err(why) => return vec![format!("{path}: {why}")],
    };
    let mut refused: Vec<String> = found.link_attributes.iter().map(|attribute| format!("{path}: `{attribute}` links a library")).collect();
    let foreign = found.foreign.iter().filter(|name| !c_library_defines(name) && !allowed(FOREIGN, name, used));
    refused.extend(foreign.map(|name| format!("{path}: declares the foreign `{name}`, which the C library does not define")));
    if !tests {
        let named = found.sonames.iter().filter(|name| !C_RUNTIME.contains(&name.as_str()) && !allowed(NO_LIBRARY, name, used));
        refused.extend(named.map(|name| format!("{path}: names the library `{name}`, which is not the C runtime's")));
    }
    refused
}

/// Whether the source file at `path` (from the repository's root) is a test's or a fixture's.
fn is_tests(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path.starts_with("tests/") || name == "tests.rs" || name.ends_with("_tests.rs")
}

/// Every allowance of the lists that `used` does not hold.
pub(crate) fn unused(used: &Used) -> Vec<String> {
    let lists = [
        ("DEPENDENCIES", DEPENDENCIES),
        ("BINDINGS", BINDINGS),
        ("LINKS", LINKS),
        ("FOREIGN", FOREIGN),
        ("DIRECTIVES", DIRECTIVES),
        ("NO_LIBRARY", NO_LIBRARY),
    ];
    let entries = lists.iter().flat_map(|(list, entries)| entries.iter().map(move |(entry, _)| (list, entry)));
    entries
        .filter(|(_, entry)| !used.contains(*entry))
        .map(|(list, entry)| format!("{list} allows `{entry}`, which nothing uses: remove it"))
        .collect()
}

/// Visits every file under `dir` but the build output, the private notes and git's own.
fn files(dir: &Path, visit: &mut impl FnMut(&Path) -> Result<(), Failure>) -> Result<(), Failure> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        if path.is_dir() {
            if !(name == "target" || name.starts_with('.')) {
                files(&path, visit)?;
            }
        } else {
            visit(&path)?;
        }
    }
    Ok(())
}

/// Holds the repository to its scope: the kernel's interfaces and the C runtime, and no other
/// library.
pub(crate) fn scope() -> Lane {
    let root = root()?;
    let (mut refused, mut used) = (Vec::new(), Used::new());
    files(&root, &mut |path| {
        let within = path.strip_prefix(&root).unwrap_or(path).to_string_lossy().into_owned();
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        let extension = path.extension().and_then(|extension| extension.to_str()).unwrap_or_default();
        if name == "Cargo.toml" {
            refused.extend(manifest(&within, &fs::read_to_string(path)?, &mut used));
        } else if name == "Cargo.lock" {
            refused.extend(lock(&within, &fs::read_to_string(path)?, &mut used));
        } else if extension == "rs" {
            let text = fs::read_to_string(path)?;
            refused.extend(source(&within, &text, is_tests(&within), &mut used));
            if name == "build.rs" {
                refused.extend(build_script(&within, &text, &mut used));
            }
        } else if ["c", "h", "cc", "cpp", "cxx", "hpp", "S", "s", "a", "so", "o"].contains(&extension) && !within.starts_with(TOYS) {
            refused.push(format!("{within}: a C source or a built library outside the loader tests' toys ({TOYS})"));
        }
        Ok(())
    })?;
    let metadata = Command::new("cargo").args(["metadata", "--format-version", "1", "--locked", "--offline"]).current_dir(&root).output()?;
    if !metadata.status.success() {
        return Err(Failure::Step(format!("cargo metadata: {}", String::from_utf8_lossy(&metadata.stderr))));
    }
    refused.extend(links(&String::from_utf8_lossy(&metadata.stdout), &mut used));
    refused.extend(unused(&used));
    if refused.is_empty() {
        Ok(())
    } else {
        Err(Failure::Step(format!(
            "worldports knows the kernel and the C runtime, and no other library:\n  {}",
            refused.join("\n  ")
        )))
    }
}
