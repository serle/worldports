//! The tables of the contract's methods: `Part::methods`' rows and `Resource::methods`' rows,
//! generated from the traits' own source, so that a method added to a trait is in its table or
//! the check fails.
//!
//! A trait is read where it is written. Most are one `trait` item. `Os`, and `Net`'s device
//! facts, are written as macros, one a file, that expand inside the trait, and inside those the
//! calls with the contract's default sit in `fallible! { .. }`: each is read from its file.

use std::{
    collections::BTreeSet,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use quote::ToTokens as _;
use syn::{
    FnArg, Item, TraitItem,
    parse::{Parse, ParseStream},
};

use crate::{Failure, Lane, root};

/// Where the parts' rows are committed.
pub(crate) const ROWS: &str = "crates/worldports/src/part/rows.rs";

/// Where the resources' rows are committed.
pub(crate) const RESOURCE_ROWS: &str = "crates/worldports/src/part/resource_rows.rs";

/// Each part: its constant of `Part`, the prefix of its entries, its trait, and the file the
/// trait is written in, under the contract crate's `src`.
pub(crate) const PARTS: &[(&str, &str, &str, &str)] = &[
    ("CLOCK", "clock", "Clock", "clock/mod.rs"),
    ("FS", "fs", "Fs", "world/fs.rs"),
    ("ENV", "env", "Env", "world/env.rs"),
    ("OS", "os", "Os", "world/os/mod.rs"),
    ("NET", "net", "Net", "world/net/mod.rs"),
    ("PROCESSES", "processes", "Processes", "world/processes/mod.rs"),
    ("SIGNALS", "signals", "Signals", "world/signals/mod.rs"),
    ("SHM", "shm", "Shm", "world/shm.rs"),
    ("LOADER", "loader", "Loader", "world/loader.rs"),
    ("RANDOM", "random", "Random", "world/random.rs"),
    ("THREADS", "threads", "Threads", "world/threads/mod.rs"),
];

/// Each resource: its constant of `Resource`, the prefix of its methods' names, its trait, and
/// the file the trait is written in, under the contract crate's `src`.
pub(crate) const RESOURCES: &[(&str, &str, &str, &str)] = &[
    ("WORLD", "world", "World", "world/mod.rs"),
    ("DESCRIPTORS", "descriptors", "Descriptors", "world/descriptor.rs"),
    ("DESCRIPTOR", "descriptor", "AsDescriptor", "world/descriptor.rs"),
    ("LEAK", "leak", "Leak", "world/mod.rs"),
    ("LEND", "lend", "LendFd", "world/crossing.rs"),
    ("GIVE", "give", "IntoOwnedFd", "world/crossing.rs"),
    ("MAPPING", "mapping", "Mapping", "world/os/resource.rs"),
    ("FORK_GUARD", "fork_guard", "ForkGuard", "world/fork.rs"),
    ("COMPLETION", "completion", "Completion", "world/ring/completion.rs"),
    ("REGION", "region", "ShmRegion", "world/shm.rs"),
    ("ATOMIC", "atomic", "AtomicWord", "world/threads/atomic.rs"),
    ("ATOMIC_BOOL", "atomic_bool", "AtomicFlag", "world/threads/atomic.rs"),
    ("ATOMIC_PTR", "atomic_ptr", "AtomicPointer", "world/threads/atomic.rs"),
    ("SCHEDULER", "scheduler", "Scheduler", "world/threads/scheduler.rs"),
    ("XDP_UMEM", "xdp_umem", "XdpUmem", "world/net/xdp.rs"),
    ("XDP_RX", "xdp_rx", "XdpRx", "world/net/xdp.rs"),
    ("XDP_TX", "xdp_tx", "XdpTx", "world/net/xdp.rs"),
    ("ENDPOINT", "endpoint", "Endpoint", "world/endpoint.rs"),
    ("STORE", "store", "Store", "world/endpoint.rs"),
];

/// One method as the tables write it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Method {
    pub(crate) name: String,
    pub(crate) body: Body,
    /// Whether a parameter is a deadline: a `Timestamp` named `deadline` or `until`.
    pub(crate) deadline: bool,
}

/// What a trait gives a method that an implementation leaves out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Body {
    /// Nothing: the method is required.
    Required,
    /// The contract's default, which answers `Unsupported`.
    Unsupported,
    /// A body that answers from the trait's other methods.
    Provided,
}

/// The items a trait's macro expands to: `() => { .. }`, read as the trait's own items are.
struct Expansion(Vec<TraitItem>);

impl Parse for Expansion {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let _arguments;
        syn::parenthesized!(_arguments in input);
        input.parse::<syn::Token![=>]>()?;
        let body;
        syn::braced!(body in input);
        let _ = input.parse::<Option<syn::Token![;]>>()?;
        Ok(Self(body.parse::<Items>()?.0))
    }
}

/// Trait items one after another: the inside of `fallible! { .. }`, and of an expansion.
struct Items(Vec<TraitItem>);

impl Parse for Items {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut items = Vec::new();
        while !input.is_empty() {
            items.push(input.parse()?);
        }
        Ok(Self(items))
    }
}

fn step(what: impl Into<String>) -> Failure {
    Failure::Step(what.into())
}

fn parsed(path: &Path) -> Result<syn::File, Failure> {
    syn::parse_file(&fs::read_to_string(path)?).map_err(|e| step(format!("{}: {e}", path.display())))
}

/// Returns the methods of `items`, the items of a trait written in the directory `dir`, in the
/// order they are written. `defaulted` is whether they sit in `fallible! { .. }`.
fn methods(dir: &Path, items: &[TraitItem], defaulted: bool, out: &mut Vec<Method>) -> Lane {
    for item in items {
        match item {
            TraitItem::Fn(method) => {
                let body = match &method.default {
                    None if defaulted => Body::Unsupported,
                    None => Body::Required,
                    // A default that only refuses: it names `unsupported()` and calls nothing of `self`.
                    Some(block) => {
                        let text = block.to_token_stream().to_string();
                        if text.contains("unsupported ()") && !text.contains("self .") {
                            Body::Unsupported
                        } else {
                            Body::Provided
                        }
                    }
                };
                let mut deadline = false;
                for input in &method.sig.inputs {
                    let FnArg::Typed(arg) = input else { continue };
                    if arg.ty.to_token_stream().to_string() != "Timestamp" {
                        continue;
                    }
                    match arg.pat.to_token_stream().to_string().as_str() {
                        "deadline" | "until" => deadline = true,
                        // The time a clock moved to: told, not waited for.
                        "to" => {}
                        other => {
                            return Err(step(format!(
                                "`{}` in {} takes a `Timestamp` named `{other}`: name a deadline `deadline`, or say here what else it is",
                                method.sig.ident,
                                dir.display()
                            )));
                        }
                    }
                }
                out.push(Method {
                    name: method.sig.ident.to_string(),
                    body,
                    deadline,
                });
            }
            TraitItem::Macro(call) => {
                let name = call.mac.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
                if name == "fallible" {
                    let inner = call.mac.parse_body::<Items>().map_err(|e| step(format!("`fallible!` in {}: {e}", dir.display())))?;
                    methods(dir, &inner.0, true, out)?;
                } else {
                    let path = dir.join(format!("{name}.rs"));
                    let rules = parsed(&path)?
                        .items
                        .into_iter()
                        .find_map(|item| match item {
                            Item::Macro(rules) if rules.ident.as_ref().is_some_and(|i| *i == name) => Some(rules),
                            _ => None,
                        })
                        .ok_or_else(|| step(format!("{} does not define the macro `{name}`", path.display())))?;
                    let expansion = rules.mac.parse_body::<Expansion>().map_err(|e| step(format!("`{name}!` in {}: {e}", path.display())))?;
                    methods(dir, &expansion.0, defaulted, out)?;
                }
            }
            TraitItem::Const(_) | TraitItem::Type(_) => {}
            other => {
                return Err(step(format!(
                    "an item of a kind the table's generator does not read, in {}: {}",
                    dir.display(),
                    other.to_token_stream()
                )));
            }
        }
    }
    Ok(())
}

/// Returns the methods of each trait of `table`, read from the traits under `src`, the contract
/// crate's.
pub(crate) fn read(src: &Path, table: &[(&str, &str, &str, &str)]) -> Result<Vec<Vec<Method>>, Failure> {
    let mut traits = Vec::new();
    for (_, _, name, file) in table {
        let path: PathBuf = src.join(file);
        let item = parsed(&path)?
            .items
            .into_iter()
            .find_map(|item| match item {
                Item::Trait(t) if t.ident == name => Some(t),
                _ => None,
            })
            .ok_or_else(|| step(format!("{} does not define the trait `{name}`", path.display())))?;
        let mut out = Vec::new();
        methods(path.parent().unwrap_or(src), &item.items, false, &mut out)?;
        traits.push(out);
    }
    Ok(traits)
}

/// Returns a rows' file, as rustfmt leaves it: `row` is the rows' type, `owner` the type of
/// the constants they are listed under.
fn generate(header: &str, owner: &str, row: &str, table: &[(&str, &str, &str, &str)], traits: &[Vec<Method>]) -> String {
    let bodies: BTreeSet<String> = traits.iter().flatten().map(|m| format!("{:?}", m.body)).collect();
    let bodies: Vec<&str> = bodies.iter().map(String::as_str).collect();
    let bodies = if bodies.len() == 1 { bodies[0].to_owned() } else { format!("{{{}}}", bodies.join(", ")) };
    let mut text = format!("{header}//! Generated by `cargo xtask part-table` from the traits' source: do not edit.\n\n");
    let _ = write!(text, "use super::{{\n    MethodBody::{bodies},\n    {owner}, {row},\n}};\n");
    for ((constant, prefix, name, _), methods) in table.iter().zip(traits) {
        let rows: Vec<String> = methods
            .iter()
            .map(|Method { name: method, body, deadline }| {
                let deadline = if *deadline { ".with_deadline()" } else { "" };
                format!("{row}::new({owner}::{constant}, \"{method}\", \"{prefix}.{method}\", {body:?}){deadline}")
            })
            .collect();
        let _ = write!(text, "\n/// `{name}`'s methods.\npub(super) const {constant}: &[{row}] = &[");
        // One row is written on the constant's line, as rustfmt joins it.
        match rows.as_slice() {
            [one] => text.push_str(one),
            rows => {
                text.push('\n');
                rows.iter().for_each(|row| {
                    let _ = writeln!(text, "    {row},");
                });
            }
        }
        text.push_str("];\n");
    }
    text
}

/// Returns the two committed files and what the traits say each holds.
fn tables(root: &Path) -> Result<[(PathBuf, String); 2], Failure> {
    let src = root.join("crates/worldports/src");
    let parts = generate(
        "//! The rows of `Part::methods`: every method of every part's trait, in the order written.\n",
        "Part",
        "PartMethod",
        PARTS,
        &read(&src, PARTS)?,
    );
    let resources = generate(
        "//! The rows of `Resource::methods`: every method of the world's own trait and of each trait of\n//! what a part hands out, in the order written.\n",
        "Resource",
        "ResourceMethod",
        RESOURCES,
        &read(&src, RESOURCES)?,
    );
    Ok([(root.join(ROWS), parts), (root.join(RESOURCE_ROWS), resources)])
}

/// Writes the rows, or with `check` fails when the committed ones are not what the traits say.
pub(crate) fn part_table(check: bool) -> Lane {
    let root = root()?;
    for (committed, text) in tables(&root)? {
        if !check {
            fs::write(&committed, &text)?;
        } else if fs::read_to_string(&committed)? != text {
            return Err(step(format!(
                "{} is not what the contract's traits say: run `cargo xtask part-table` and review the change",
                committed.display()
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, env, fs, process};

    use worldports::{MethodBody, Part, Resource};

    use super::{Body, PARTS, RESOURCES, part_table, read};
    use crate::root;

    /// The committed rows are the ones the traits' source gives: a method added to a trait, or
    /// one whose default changed, fails here until the rows are written again.
    #[test]
    fn the_committed_rows_are_what_the_traits_say() {
        part_table(true).expect("the rows are current");
    }

    /// The generator's table of parts is `Part`'s: each variant's name and trait.
    #[test]
    fn the_generators_parts_are_the_contracts() {
        let ours: Vec<_> = PARTS.iter().map(|(_, prefix, name, _)| (*prefix, *name)).collect();
        let theirs: Vec<_> = Part::ALL.iter().map(|p| (p.name(), p.trait_name())).collect();
        assert_eq!(ours, theirs);
    }

    /// The generator's table of resources is `Resource`'s: each constant's name and trait.
    #[test]
    fn the_generators_resources_are_the_contracts() {
        let ours: Vec<_> = RESOURCES.iter().map(|(constant, prefix, name, _)| (format!("Resource::{constant}"), *prefix, *name)).collect();
        let theirs: Vec<_> = Resource::ALL.iter().map(|r| (format!("{r:?}"), r.name(), r.trait_name())).collect();
        assert_eq!(ours, theirs);
    }

    fn api() -> String {
        fs::read_to_string(root().expect("the repository").join("crates/worldports/public-api.txt")).expect("the public API")
    }

    /// The methods of the trait `name` as rustdoc lists them.
    fn listed<'a>(api: &'a str, name: &str) -> BTreeSet<&'a str> {
        let (plain, unsafe_) = (format!("pub fn worldports::{name}::"), format!("pub unsafe fn worldports::{name}::"));
        api.lines()
            .filter_map(|line| line.strip_prefix(&plain).or_else(|| line.strip_prefix(&unsafe_)))
            .filter_map(|rest| rest.split(['(', '<']).next())
            .collect()
    }

    /// Every method of a part's trait and of a resource's has a row and every row is a method,
    /// by a second reading of the traits: the crate's public API as rustdoc lists it after
    /// every macro has expanded (`public-api.txt`, which its own lane keeps current).
    #[test]
    fn the_rows_are_the_methods_rustdoc_lists() {
        let api = api();
        for part in Part::ALL {
            let rows: BTreeSet<&str> = part.methods().iter().map(|m| m.name()).collect();
            assert_eq!(rows, listed(&api, part.trait_name()), "`{}`'s rows against its methods in public-api.txt", part.trait_name());
            assert_eq!(rows.len(), part.methods().len(), "a method of `{}` has two rows", part.trait_name());
        }
        for resource in Resource::ALL {
            let rows: BTreeSet<&str> = resource.methods().iter().map(|m| m.name()).collect();
            assert_eq!(rows, listed(&api, resource.trait_name()), "`{}`'s rows against its methods in public-api.txt", resource.trait_name());
            assert_eq!(rows.len(), resource.methods().len(), "a method of `{}` has two rows", resource.trait_name());
        }
    }

    /// The public traits with no rows, each with the reason: a trait added to the contract is a
    /// part's, a resource's, or named here.
    const WITHOUT_ROWS: &[(&str, &[&str])] = &[
        ("a marker: it has no method", &["AsPidfd", "AsSocket", "Fd", "Mapped", "Scheduled", "Stateless"]),
        ("sealed: the contract's own types implement it", &["CellScope", "Discard", "RegisterWord", "RingIssuer", "Word"]),
        (
            "an extension: every world, or every library call, has the contract's one implementation",
            &["LibraryCallExt", "WorldExt"],
        ),
        ("a named bound: every world whose types have the bounds is one, and it has no method", &["ShareFds"]),
        (
            "a seam between a memory's owner and a poster: the layers above implement it, and no world answers it",
            &["Booked", "DevmemBuffer", "DirectBuffer", "XdpBuffer", "ZcrxBuffer", "ZeroCopyBuffer"],
        ),
        (
            "a program's or a library's: it declares a call, a service, a store or a worker, and a world is handed it",
            &[
                "Call",
                "Convention",
                "Handle",
                "Lend",
                "LibraryCall",
                "LiveEndpoint",
                "LiveStore",
                "Port",
                "SystemCall",
                "Table",
                "WorkerMain",
            ],
        ),
    ];

    /// Every public trait of the contract is a part's, a resource's, or one of `WITHOUT_ROWS`:
    /// so every trait method a world answers has a row. The conformance suite's own traits (a
    /// forker, a simulator's seam) are the caller's, not the contract's.
    #[test]
    fn every_trait_a_world_answers_has_rows() {
        let api = api();
        let public: BTreeSet<&str> = api
            .lines()
            .filter_map(|line| line.strip_prefix("pub trait worldports::").or_else(|| line.strip_prefix("pub unsafe trait worldports::")))
            .filter(|rest| !rest.starts_with("prelude::") && !rest.starts_with("conformance::"))
            .filter_map(|rest| rest.split(['<', ':', ' ']).next())
            .collect();
        let mut known: Vec<&str> = Part::ALL.iter().map(|p| p.trait_name()).chain(Resource::ALL.iter().map(|r| r.trait_name())).collect();
        known.extend(WITHOUT_ROWS.iter().flat_map(|(_, traits)| traits.iter().copied()));
        assert_eq!(known.len(), known.iter().collect::<BTreeSet<_>>().len(), "a trait is named twice");
        assert_eq!(known.into_iter().collect::<BTreeSet<_>>(), public, "the traits with rows or a reason, against the public traits");
        for (reason, traits) in WITHOUT_ROWS {
            assert!(!reason.is_empty());
            if reason.starts_with("a marker") {
                for name in *traits {
                    assert!(listed(&api, name).is_empty(), "`{name}` has a method, and so is no marker");
                }
            }
        }
    }

    /// A trait written as the contract's are: a required method, a default that refuses, a body
    /// of its own, a `fallible!` block, and a macro in a file of its name with a `fallible!`
    /// block inside. A method missed here is a method missed in `Os`.
    #[test]
    fn a_trait_written_through_macros_is_read_whole() {
        let src = env::temp_dir().join(format!("worldports-part-table-{}", process::id()));
        for (_, _, name, file) in PARTS {
            let path = src.join(file);
            fs::create_dir_all(path.parent().expect("a directory")).expect("the directory");
            let text = format!(
                "pub trait {name}: Sized {{\n type Handle;\n fn required(&self) -> u32;\n fn refusing(&self) -> io::Result<()> {{ Err(unsupported()) }}\n \
                 fn composed(&self) -> u32 {{ self.required() + 1 }}\n fallible! {{ fn defaulted(&self, to: Timestamp) -> io::Result<()>; unsafe fn raw(&self, deadline: Timestamp) -> io::Result<()>; }}\n extra_calls!();\n}}\n"
            );
            fs::write(&path, text).expect("the trait");
            let extra = "macro_rules! extra_calls {\n () => {\n /// A call.\n fn expanded(&self) -> u32;\n fallible! {\n fn expanded_default<T>(&self, t: [T; 2]) -> io::Result<T>;\n }\n };\n}\n";
            fs::write(path.with_file_name("extra_calls.rs"), extra).expect("the macro");
        }
        let parts = read(&src, PARTS);
        fs::remove_dir_all(&src).expect("the directory removed");
        let parts = parts.expect("every trait is read");
        let want = [
            ("required", Body::Required),
            ("refusing", Body::Unsupported),
            ("composed", Body::Provided),
            ("defaulted", Body::Unsupported),
            ("raw", Body::Unsupported),
            ("expanded", Body::Required),
            ("expanded_default", Body::Unsupported),
        ];
        assert_eq!(parts.len(), PARTS.len());
        for methods in parts {
            let got: Vec<_> = methods.iter().map(|m| (m.name.as_str(), m.body)).collect();
            assert_eq!(got, want);
            let timed: Vec<_> = methods.iter().filter(|m| m.deadline).map(|m| m.name.as_str()).collect();
            assert_eq!(timed, ["raw"], "the methods with a `Timestamp` named `deadline`");
        }
        // The generator's three bodies are the table's.
        assert_eq!(
            format!("{:?}", [Body::Required, Body::Unsupported, Body::Provided]),
            format!("{:?}", [MethodBody::Required, MethodBody::Unsupported, MethodBody::Provided])
        );
    }
}
