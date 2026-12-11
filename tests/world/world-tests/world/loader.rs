//! `Host`'s loader against the real link map: the coherence rules of `Loader` on a library every
//! process has, the refusal of a token it did not hand out, and a nested `cached`; and the
//! generic coherence check on every world.

use std::{
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::NonNull,
};

use worldports::{
    Issuer, Library, LoadedObject, Loader, Scheduled, Threads, World, WorldCell,
    conformance::{LoaderProbe, loader_coherence},
};
use worldports_host::{Host, parts};

/// The C library: in every process's link map, defining `getpid` at `GLIBC_2.2.5` on x86-64.
const LIBC: &core::ffi::CStr = c"libc.so.6";

/// Rules 1, 2, 3, 5, 6 and 7 of `Loader`'s coherence, on the C library's `getpid`.
#[test]
#[cfg_attr(miri, ignore = "dlopen and dladdr are foreign calls Miri cannot make")]
fn the_hosts_answers_describe_one_link_map() {
    let l = Host.loader();
    let libc = l.in_process(LIBC).expect("the C library is in every process's link map");
    let object = l.object_of(libc);
    let getpid = l.symbol(libc, c"getpid").expect("the C library defines getpid");

    assert_eq!(l.object_at(getpid), Some(object), "rule 1: the definition is in the library's object");
    assert_eq!(l.in_process(LIBC).map(|again| l.object_of(again)), Some(object), "rule 2: one identity per object");
    let global = l.global_symbol(c"getpid").expect("getpid is in the global scope");
    assert_eq!(l.object_at(global), Some(object), "rule 3: the global scope finds the C library's getpid");

    let map = l.link_map();
    assert_eq!(map.first(), Some(&l.object_of(l.main_program())), "rule 5: the main program is first");
    assert_eq!(l.file_of(map[0]), None, "rule 5: the main program has no file name");
    assert!(map.contains(&object), "the C library is in the link map: {map:?}");

    assert!(!l.is_undefined_at(getpid), "rule 6: a definition is not undefined");
    let mapped = l.mapped_file_at(getpid).expect("getpid's page maps a file");
    assert!(mapped.is_absolute() && mapped.to_string_lossy().contains("libc"), "rule 7: {mapped:?}");

    let file = l.file_of(object).expect("the C library has a file name");
    assert!(file.to_string_lossy().contains("libc.so.6"), "{file:?}");
    let name = l.symbol_at(getpid).expect("dladdr names getpid's definition");
    assert_eq!(l.global_symbol(&name), Some(getpid), "the name dladdr gives finds the same definition: {name:?}");
}

/// Rule 4: a versioned lookup answers only the node asked for.
#[test]
#[cfg(target_arch = "x86_64")]
#[cfg_attr(miri, ignore = "dlvsym is a foreign call Miri cannot make")]
fn a_versioned_lookup_answers_only_its_node() {
    let l = Host.loader();
    let libc = l.in_process(LIBC).expect("the C library is in every process's link map");
    assert_eq!(l.versioned_symbol(libc, c"getpid", c"GLIBC_2.2.5"), l.symbol(libc, c"getpid"));
    assert_eq!(l.versioned_symbol(libc, c"getpid", c"WORLDPORTS_9"), None);
    assert_eq!(l.global_versioned_symbol(c"getpid", c"GLIBC_2.2.5"), l.global_symbol(c"getpid"));
    assert_eq!(l.global_versioned_symbol(c"getpid", c"WORLDPORTS_9"), None);
}

/// Rule 8, and the host's soundness: a token whose handle `Host` never handed out is refused
/// before `dlsym` reads through it, even when it carries `Host`'s own issuer.
#[test]
fn a_token_the_host_did_not_hand_out_is_refused() {
    let l = Host.loader();
    let ours = l.main_program().issuer();
    for forged in [Library::new(0xdead, ours), Library::new(l.main_program().raw(), Issuer::fresh())] {
        let refused = catch_unwind(AssertUnwindSafe(|| l.symbol(forged, c"getpid")));
        assert!(refused.is_err(), "{forged:?} was answered");
        let refused = catch_unwind(AssertUnwindSafe(|| l.object_of(forged)));
        assert!(refused.is_err(), "{forged:?} was answered");
    }
}

/// Each loader's issuer is its own, and every fresh one is new.
#[test]
fn issuers_are_unique() {
    let (a, b) = (Issuer::fresh(), Issuer::fresh());
    assert_ne!(a, b);
    assert!(a.get() >= 1 && b.get() > a.get(), "{a:?} then {b:?}");
    assert_ne!(Host.loader().main_program().issuer(), outside::Bench::new().loader().main_program().issuer());
}

/// A `cached` value's `init` may read another static through `cached`: no world holds a lock
/// across `init`.
#[test]
fn a_cached_value_may_read_another_cached_value() {
    static TABLE: WorldCell<u32> = WorldCell::new();
    static LIBRARY: WorldCell<u32> = WorldCell::new();
    let one = "one thread";
    assert_eq!(Host.cached(&TABLE, || Host.cached(&LIBRARY, || 2).expect(one) + 1), Some(&3));

    static COMPOSED_TABLE: WorldCell<u32> = WorldCell::new();
    static COMPOSED_LIBRARY: WorldCell<u32> = WorldCell::new();
    let w = parts! {};
    assert_eq!(w.cached(&COMPOSED_TABLE, || w.cached(&COMPOSED_LIBRARY, || 4).expect(one) + 1), Some(&5));
}

/// The generic coherence check passes on `Host` and `parts! {}` with the C library's `getpid` as
/// the probe, and on the bench, which loads nothing, without one: rules 5 and 8 there.
#[test]
#[cfg_attr(miri, ignore = "dlopen and dladdr are foreign calls Miri cannot make")]
fn every_world_is_coherent() {
    let version = cfg!(target_arch = "x86_64").then_some(c"GLIBC_2.2.5");
    let probe = |l: &dyn Fn(&core::ffi::CStr) -> Option<Library>| LoaderProbe {
        library: l(LIBC).expect("the C library is in every process's link map"),
        defined: c"getpid",
        version,
        soname: Some(LIBC),
    };
    let host = Host.loader();
    loader_coherence(host, Some(probe(&|s| host.in_process(s)))).expect("Host's loader is coherent");
    let composed = parts! {};
    let l = composed.loader();
    loader_coherence(l, Some(probe(&|s| l.in_process(s)))).expect("parts!'s loader is coherent");
    loader_coherence(outside::Bench::new().loader(), None).expect("the bench's loader is coherent");
}

/// The contract's defaults refuse a token another world issued (rule 8), so a double that keeps
/// them is not silently answering `None`.
#[test]
fn the_contracts_defaults_refuse_a_token_of_another_world() {
    let bench = outside::Bench::new();
    let foreign = Host.loader().main_program();
    let refused = catch_unwind(AssertUnwindSafe(|| bench.loader().symbol(foreign, c"getpid")));
    assert!(refused.is_err(), "the default `symbol` answered Host's token");
    let refused = catch_unwind(AssertUnwindSafe(|| bench.loader().file_of(Host.loader().object_of(foreign))));
    assert!(refused.is_err(), "the default `file_of` answered Host's token");
}

/// A double that opens one library but keeps the default link map, the main program alone.
#[derive(Clone)]
struct OpensOneLibrary(Issuer);

impl<T: Threads> Scheduled<T> for OpensOneLibrary {}

// SAFETY: it answers no address: every lookup keeps the contract's default, `None`.
unsafe impl Loader for OpensOneLibrary {
    fn main_program(&self) -> Library {
        Library::new(0, self.0)
    }
    fn object_of(&self, lib: Library) -> LoadedObject {
        assert_eq!(lib.issuer(), self.0, "rule 8: a token of another world");
        LoadedObject::new(lib.raw(), self.0, None)
    }
    fn is_undefined_at(&self, addr: NonNull<c_void>) -> bool {
        let _ = addr;
        false
    }
}

/// A loader double that opens a library and keeps the default `link_map` breaks rule 5, and the
/// failure says which method to override.
#[test]
fn an_opened_library_missing_from_the_link_map_names_link_map() {
    let l = OpensOneLibrary(Issuer::fresh());
    let opened = Library::new(1, l.0);
    let broken = loader_coherence(
        &l,
        Some(LoaderProbe {
            library: opened,
            defined: c"quote",
            version: None,
            soname: None,
        }),
    )
    .expect_err("rule 5");
    assert_eq!(broken.rule(), 5);
    assert!(broken.what().contains("overrides `Loader::link_map`"), "{broken}");
}

/// A loader double that opens a library but does not find it again with `in_process` breaks
/// rule 2's `in_process` clause, and the checker names it.
#[test]
fn an_opened_library_in_process_does_not_find_breaks_rule_2() {
    let l = OpensOneLibrary(Issuer::fresh());
    let opened = Library::new(1, l.0);
    let probe = LoaderProbe {
        library: opened,
        defined: c"quote",
        version: None,
        soname: Some(c"libquote.so.1"),
    };
    let broken = loader_coherence(&l, Some(probe)).expect_err("rule 2");
    assert_eq!(broken.rule(), 2);
    assert!(broken.what().contains("`in_process(\"libquote.so.1\")` answers None"), "{broken}");
}

/// A loader double whose `issuer` is overridden apart from `main_program`: the tokens it makes
/// carry one id and `issuer()` answers another.
#[derive(Clone)]
struct TwoIssuers {
    tokens: Issuer,
    claimed: Issuer,
}

impl<T: Threads> Scheduled<T> for TwoIssuers {}

// SAFETY: it answers no address: every lookup keeps the contract's default, `None`.
unsafe impl Loader for TwoIssuers {
    fn issuer(&self) -> Issuer {
        self.claimed
    }
    fn main_program(&self) -> Library {
        Library::new(0, self.tokens)
    }
    fn object_of(&self, lib: Library) -> LoadedObject {
        LoadedObject::new(lib.raw(), self.tokens, None)
    }
    fn is_undefined_at(&self, addr: NonNull<c_void>) -> bool {
        let _ = addr;
        false
    }
}

/// A loader whose `issuer()` is not the id on its `main_program` token breaks rule 8, caught
/// before any other rule, and the failure names both methods.
#[test]
fn an_issuer_apart_from_the_main_programs_breaks_rule_8() {
    let l = TwoIssuers {
        tokens: Issuer::fresh(),
        claimed: Issuer::fresh(),
    };
    let broken = loader_coherence(&l, None).expect_err("rule 8");
    assert_eq!(broken.rule(), 8);
    assert!(broken.what().contains("`Loader::issuer` answers"), "{broken}");
    assert!(broken.what().contains("`main_program`'s token"), "{broken}");
}
