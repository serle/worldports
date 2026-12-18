//! The suite's list of its cases is whole, says what each case needs, and runs against what a
//! world declares it serves.
//!
//! Doors: `conformance::cases`, `conformance::fork_cases`, `ListedCase`, `Served`.

use std::{collections::BTreeSet, fs, path::Path};

use outside::Bench;
use worldports::{
    Loader, Part, PartMethod, World,
    conformance::{self, Breach, ListedCase, LoaderProbe, LoaderSet, NotRun, Outcome, Served},
};
use worldports_host::{Host, ManualClock, parts};

use crate::{
    alone,
    conformance::{ALONE, FORKED, ON_BOTH, ON_EVERY_WORLD, RealFork},
    library_sets,
};

/// The names the list gives: the plain cases, then the ones that fork, then the ones that take
/// a probe.
fn names() -> Vec<&'static str> {
    listed().map(|case| case.name()).collect()
}

/// Every listed case, of the three lists.
fn listed() -> impl Iterator<Item = ListedCase<Host>> {
    conformance::cases::<Host>()
        .chain(conformance::fork_cases::<Host>())
        .chain(conformance::probe_cases::<Host>())
        .chain(conformance::link_cases::<Host>())
}

/// The listed cases whose own test is not one of `conformance`'s macros: each is called by name
/// where its own error is checked (`net`, `loader`, `library_sets`).
const BY_NAME: &[&str] = &[
    "fds_truncation",
    "loader_coherence",
    "loader_set_coherence",
    "xdp_round_trip",
    "xdp_drop_counted",
    "xdp_shared_umem",
    "xdp_link_down",
    "xdp_fill_ring_full",
    "xdp_queue_bound",
    "xdp_booked_parts",
];

/// Every case is listed once, and the list is the cases this binary runs one test each for.
#[test]
fn every_case_is_listed_once_and_the_tests_run_the_same_ones() {
    let listed = names();
    let once: BTreeSet<_> = listed.iter().copied().collect();
    assert_eq!(once.len(), listed.len(), "a case is listed twice");
    let tested: Vec<_> = [ON_EVERY_WORLD, ON_BOTH, ALONE, FORKED, BY_NAME].concat();
    assert_eq!(once, tested.iter().copied().collect(), "the list against the cases with a test of their own");
    assert_eq!(tested.len(), once.len(), "a case has two tests");
    let forking: Vec<_> = conformance::fork_cases::<Host>().map(|case| case.name()).collect();
    assert_eq!(forking.iter().collect::<BTreeSet<_>>(), FORKED.iter().collect(), "the cases that fork");
    assert!(conformance::fork_cases::<Host>().all(|case| case.forks() && case.needs_own_process()));
    let alone: BTreeSet<_> = conformance::cases::<Host>().filter(ListedCase::needs_own_process).map(|case| case.name()).collect();
    assert_eq!(alone, ALONE.iter().copied().collect(), "the cases that need the process to themselves");
    assert!(conformance::cases::<Host>().all(|case| !case.forks() && !case.takes_probe()));
    let probing: Vec<_> = conformance::probe_cases::<Host>().map(|case| case.name()).collect();
    assert_eq!(probing, ["loader_coherence", "loader_set_coherence"]);
    assert!(
        conformance::probe_cases::<Host>()
            .chain(conformance::link_cases::<Host>())
            .all(|case| case.takes_probe() && !case.forks() && !case.needs_own_process() && !case.waits())
    );
}

/// Every function of the suite that checks a world is listed: a case added to the suite and
/// left out of the list fails here. The functions are read from the crate's public API as
/// rustdoc lists it: every function that answers `Ok(())` or one of the suite's three errors.
/// The ones that are no case of the list take something else than a world: a simulator, an
/// observed run, a convention, a second world, or a world with one more bound.
#[test]
fn every_function_shaped_as_a_case_is_listed() {
    let api = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../crates/worldports/public-api.txt");
    let api = fs::read_to_string(api).expect("the contract's public API");
    let checks: Vec<(&str, &str)> = api
        .lines()
        .filter_map(|line| line.strip_prefix("pub fn worldports::conformance::"))
        .filter(|rest| {
            ["Breach", "CutIncoherence", "Incoherence"]
                .iter()
                .any(|error| rest.ends_with(&format!("-> core::result::Result<(), worldports::conformance::{error}>")))
        })
        .filter_map(|rest| rest.split_once('<'))
        // A method of a type (`ListedCase<W>::run`) is no function of the suite.
        .filter(|(name, _)| name.starts_with(|first: char| first.is_ascii_lowercase()))
        .collect();
    assert!(checks.len() > 100, "{} checks read from the public API", checks.len());
    let shaped = |shape: &str| -> BTreeSet<&str> { checks.iter().filter(|(_, rest)| rest.starts_with(shape)).map(|(name, _)| *name).collect() };
    let names = |cases: Vec<&'static str>| -> BTreeSet<&str> { cases.into_iter().collect() };
    assert_eq!(shaped("W: worldports::World>(&W) ->"), names(conformance::cases::<Host>().map(|case| case.name()).collect()));
    assert_eq!(
        shaped("W: worldports::World>(&W, &impl worldports::conformance::Forker) ->"),
        names(conformance::fork_cases::<Host>().map(|case| case.name()).collect())
    );
    assert_eq!(shaped("L: worldports::Loader>("), names(conformance::probe_cases::<Host>().map(|case| case.name()).collect()));
    assert_eq!(
        shaped("W: worldports::World>(&W, &worldports::conformance::XdpLink<'_>) ->"),
        names(conformance::link_cases::<Host>().map(|case| case.name()).collect())
    );
    // What is left takes no world alone, and is named by what it takes.
    let elsewhere = [
        "S: worldports::conformance::Simulator>(&S) ->",
        "R: worldports::conformance::ObservedRun>(&R) ->",
        "C: worldports::LibraryCall>(",
        "W: worldports::World, V: worldports::World>(&W, &V) ->",
        "W: worldports::ShareFds>(&W) ->",
    ];
    let listed = names(self::names());
    for (name, rest) in &checks {
        assert!(
            listed.contains(name) || elsewhere.iter().any(|shape| rest.starts_with(shape)),
            "`{name}` checks a world and is in no list: {rest}"
        );
    }
}

/// A case's calls are methods of the parts' traits with facts in the catalogue, sorted and named
/// once, and its parts are theirs.
#[test]
fn a_cases_calls_are_methods_of_its_parts() {
    for case in listed() {
        let mut sorted = case.requires().to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(case.requires(), sorted, "{}'s calls are sorted and named once", case.name());
        let mut parts = BTreeSet::new();
        for call in case.requires() {
            let method = PartMethod::of_entry(call).unwrap_or_else(|| panic!("{}: `{call}` is no method of a part", case.name()));
            assert!(method.facts().is_some(), "{}: `{call}` has no facts", case.name());
            parts.insert(method.part());
        }
        assert_eq!(case.needs().collect::<BTreeSet<_>>(), parts, "{}", case.name());
        assert_eq!(ListedCase::<Host>::named(case.name()).map(|found| found.name()), Some(case.name()));
    }
    assert!(ListedCase::<Host>::named("no_such_case").is_none());
}

/// `Host` and the reference parts serve everything: every case passes, by the list alone.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn the_reference_worlds_pass_the_whole_list() {
    if !alone() {
        return;
    }
    let (x, y) = (library_sets::toy("listed", "x"), library_sets::toy("listed", "y"));
    let members = [&*x, &*y];
    // The reference loaders of one process share their tokens: one probe and one set serve both.
    let loader = Host.loader();
    let libc = c"libc.so.6";
    let served = Served {
        own_process: true,
        forker: Some(&RealFork),
        loader_probe: Some(LoaderProbe {
            library: loader.in_process(libc).expect("the C library is in every process's link map"),
            defined: c"getpid",
            version: None,
            soname: Some(libc),
        }),
        loader_set: Some(LoaderSet {
            library: library_sets::set_of(loader, &members).expect("the set"),
            members: &members,
        }),
        ..Served::everything()
    };
    for report in [served.check(&Host), served.check(&parts! {})] {
        assert!(report.is_clean(), "{report}");
        // The cases that move frames over a link need capabilities and a link this test has
        // not: they are reported as not run, and run where a link is given.
        let on_link: Vec<_> = conformance::link_cases::<Host>().map(|case| case.name()).collect();
        assert_eq!(report.not_run().collect::<Vec<_>>(), on_link, "{report}");
        assert!(on_link.iter().all(|case| matches!(report.outcome(case), Some(Outcome::NotRun(NotRun::NoXdpLink)))), "{report}");
        assert_eq!(report.passed().count(), names().len() - on_link.len(), "{report}");
    }
    // Without the probes the two cases that take one are reported, not left out.
    let report = Served {
        loader_probe: None,
        loader_set: None,
        ..served
    }
    .check(&Host);
    assert!(report.is_clean(), "{report}");
    assert!(matches!(report.outcome("loader_coherence"), Some(Outcome::NotRun(NotRun::NoLoaderProbe))), "{report}");
    assert!(matches!(report.outcome("loader_set_coherence"), Some(Outcome::NotRun(NotRun::NoLoaderSet))), "{report}");
    assert_eq!(report.outcomes().len(), names().len());
}

/// A loader that breaks a coherence rule is a breach of the listed case, carrying the rule.
#[test]
#[cfg_attr(miri, ignore = "dlopen and dladdr are foreign calls Miri cannot make")]
fn a_probe_case_reports_the_rule_broken() {
    let case = ListedCase::<Host>::named("loader_coherence").expect("a listed case");
    // A symbol the C library does not define: rule 1 cannot be checked on it.
    let probe = LoaderProbe {
        library: Host.loader().in_process(c"libc.so.6").expect("the C library"),
        defined: c"worldports_no_such_symbol",
        version: None,
        soname: None,
    };
    let served = Served {
        loader_probe: Some(probe),
        ..Served::everything()
    };
    let outcome = served.outcome(&Host, &case);
    assert!(
        matches!(&outcome, Outcome::Breached(Breach::Incoherent { case: "loader_coherence", source }) if source.rule() == 1),
        "{outcome}"
    );
    assert!(outcome.is_failure());
    let Outcome::Breached(breach) = outcome else { unreachable!() };
    assert_eq!((breach.case(), breach.call(), breach.is_unserved()), ("loader_coherence", None, false));
}

/// A case that takes a probe is run through a `Served`, and says so when run without one.
#[test]
#[should_panic(expected = "`loader_set_coherence` takes a probe: run it with `Served::outcome`")]
fn a_probe_case_run_by_hand_panics() {
    let _ = ListedCase::<Host>::named("loader_set_coherence").expect("a listed case").run(&Host);
}

/// Without a process of its own and without a forker, the caller runs neither the cases that
/// raise signals nor the ones that fork, and the report says which and why.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_shared_process_runs_no_signal_and_no_fork_case() {
    let shared = Served::everything();
    let case = |name| ListedCase::<Host>::named(name).expect("a listed case");
    assert_eq!(shared.not_run(&case("subscribe_and_raise")), Some(NotRun::SharedProcess));
    assert_eq!(shared.not_run(&case("ring_forked")), Some(NotRun::SharedProcess));
    assert_eq!(shared.not_run(&case("fs_round_trip")), None);
    let own = Served { own_process: true, ..shared };
    assert_eq!(own.not_run(&case("ring_forked")), Some(NotRun::NoForker));
    assert_eq!(own.not_run(&case("subscribe_and_raise")), None);
    let still = Served { clock_moves: false, ..own };
    assert_eq!(still.not_run(&case("sleep_by_deadline")), Some(NotRun::ClockDoesNotMove));
    assert!(matches!(shared.outcome(&Host, &case("ring_forked")), Outcome::NotRun(NotRun::SharedProcess)));
}

/// The parts the outside bench serves, and the calls of them it leaves out.
const BENCH_PARTS: &[Part] = &[Part::CLOCK, Part::FS, Part::ENV, Part::OS, Part::SHM, Part::LOADER, Part::RANDOM];
const BENCH_LEAVES_OUT: &[&str] = &[
    "fs.statx",
    "fs.rename_at",
    "os.umask",
    "os.poller_create",
    "os.process_exists",
    "os.udmabuf_create",
    "os.ring_register_buffer",
    "os.mlock",
    "os.procmap_query",
    "os.udmabuf_create_list",
    "os.descriptor_kind",
    "os.ring_setup_single_issuer",
    "os.ring_zcrx_register",
    "os.ring_zcrx_register_dma_buf",
    "os.ring_zcrx_bytes",
    "os.ring_zcrx_refill",
];

/// A world that serves a subset declares it and runs the whole list: the bench passes what it
/// serves, and every other case says it is unserved. The bench's clock moves only by hand.
#[test]
fn the_bench_declares_its_subset_and_runs_the_whole_list() {
    let served = Served {
        except: BENCH_LEAVES_OUT,
        clock_moves: false,
        ..Served::parts(BENCH_PARTS)
    };
    let report = served.check(&Bench::new());
    assert!(report.is_clean(), "{report}");
    let passed: BTreeSet<_> = report.passed().collect();
    assert!(ON_EVERY_WORLD.iter().all(|case| passed.contains(case)), "{report}: every case the bench has a test for passes");
    assert!(report.unserved().count() >= 20, "{report}");
}

/// A declaration that differs from the world is a failure, either way round.
#[test]
fn a_declaration_the_world_does_not_match_fails() {
    let bench = Bench::new();
    let case = |name| ListedCase::<Bench>::named(name).expect("a listed case");
    // Declared served, and left out by the world.
    let too_much = Served::parts(&Part::ALL);
    let outcome = too_much.outcome(&bench, &case("command_path"));
    assert!(matches!(&outcome, Outcome::LeftOut(breach) if breach.call() == Some("processes.spawn")), "{outcome}");
    assert!(outcome.is_failure());
    // Declared unserved, and served.
    let too_little = Served::parts(&[Part::CLOCK]);
    let outcome = too_little.outcome(&bench, &case("fs_round_trip"));
    assert!(matches!(outcome, Outcome::ServedAfterAll), "{outcome}");
    assert!(outcome.is_failure());
    let report = Served { clock_moves: false, ..too_little }.check(&bench);
    assert!(!report.is_clean());
    assert!(report.to_string().contains("fs_round_trip: PASSED, though declared unserved"), "{report}");
    assert!(matches!(report.outcome("fs_round_trip"), Some(Outcome::ServedAfterAll)));
    // An excepted call makes its cases unserved, and no other.
    let without_rename = Served {
        except: &["fs.rename_at"],
        ..Served::everything()
    };
    assert!(!without_rename.serves(&ListedCase::<Host>::named("rename_noreplace").expect("a listed case")));
    assert!(without_rename.serves(&ListedCase::<Host>::named("fs_rename").expect("a listed case")));
}

/// The cases that do not wait on the clock return on a clock nothing moves, and pass.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_case_that_does_not_wait_passes_on_a_clock_nothing_moves() {
    if !alone() {
        return;
    }
    let served = Served {
        clock_moves: false,
        own_process: true,
        forker: Some(&RealFork),
        ..Served::everything()
    };
    let report = served.check(&parts! { clock: ManualClock::at("2026-12-09T14:30:00Z") });
    assert!(report.is_clean(), "{report}");
    let waiting: BTreeSet<_> = listed().filter(|case| case.waits() || case.takes_probe()).map(|case| case.name()).collect();
    assert_eq!(report.not_run().collect::<BTreeSet<_>>(), waiting, "{report}");
}
