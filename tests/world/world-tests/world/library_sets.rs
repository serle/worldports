//! `Loader::open_set` on `Host`, with small C libraries that use each other's symbols and record
//! nothing of it: what a set resolves, what it keeps to itself, what the dynamic linker's own
//! rules make of two sets and of a member loaded first, and how a set fails.
//!
//! Each test loads a family of its own, built by this crate's build script, so the tests hold in
//! one process in any order.
//!
//! Doors: `loader.open_set`, `loader.open`, `loader.in_process`, `loader.symbol`,
//! `loader.global_symbol`, `loader.object_of`, `loader.file_of`, `loader.link_map`,
//! `conformance::loader_set_coherence`, `Kernel::leak`, `Sandbox::denying`.

use std::{
    env,
    ffi::{CStr, CString, c_char, c_int, c_void},
    io, mem,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use worldports::{
    Issuer, Library, LoadFailure, LoadFlags, LoadedObject, Loader, Reach, Verdict, World,
    conformance::{loader_set_coherence, panic_text},
};
use worldports_host::{Host, Kernel, Leaked, Observer, RawCall, Sandbox, SiteObserver, TypedCall, observed, parts};

/// The soname of the library `name` of the family `family`.
#[track_caller]
pub(crate) fn toy(family: &str, name: &str) -> CString {
    let built = Path::new(env!("WORLD_TESTS_TOYS"));
    let searched = env::var_os("LD_LIBRARY_PATH").is_some_and(|paths| env::split_paths(&paths).any(|dir| dir == built));
    assert!(
        searched,
        "the test libraries are found by their sonames when cargo or nextest runs the tests: {built:?} is not on LD_LIBRARY_PATH"
    );
    CString::new(format!("libworldtests_{family}_{name}.so.1")).expect("a name holds no NUL")
}

/// Opens `members` as one set, each resolved now and kept local.
pub(crate) fn set_of(l: &impl Loader, members: &[&CStr]) -> Result<Library, LoadFailure> {
    // SAFETY: the members are this crate's own test libraries, which have no initialiser, no
    // thread-local storage and no destructor, and whose functions are called at their C types.
    unsafe { l.open_set(members, LoadFlags::standard()) }
}

/// Opens the one library `soname`, resolved now and kept local.
fn alone_of(l: &impl Loader, soname: &CStr) -> Result<Library, LoadFailure> {
    // SAFETY: as `set_of`: one of this crate's own test libraries.
    unsafe { l.open(soname, LoadFlags::standard()) }
}

/// Calls `name` of `lib`, a test library's `int name(void)`.
#[track_caller]
fn int_of(l: &impl Loader, lib: Library, name: &CStr) -> c_int {
    let at = l.symbol(lib, name).unwrap_or_else(|| panic!("{name:?} is not found through {lib:?}"));
    // SAFETY: every function a test names here is declared `int f(void)` in its C source.
    let function = unsafe { mem::transmute::<*mut c_void, extern "C" fn() -> c_int>(at.as_ptr()) };
    function()
}

/// Calls `name` of `lib`, a test library's `const char *name(void)`.
#[track_caller]
fn text_of(l: &impl Loader, lib: Library, name: &CStr) -> String {
    let at = l.symbol(lib, name).unwrap_or_else(|| panic!("{name:?} is not found through {lib:?}"));
    // SAFETY: every function a test names here is declared `const char *f(void)` in its C source.
    let function = unsafe { mem::transmute::<*mut c_void, extern "C" fn() -> *const c_char>(at.as_ptr()) };
    // SAFETY: each such function returns a string literal of its library, which is never unloaded.
    unsafe { CStr::from_ptr(function()) }.to_string_lossy().into_owned()
}

/// The member `soname` of an open set, as its own token.
#[track_caller]
fn member(l: &impl Loader, soname: &CStr) -> Library {
    l.in_process(soname).unwrap_or_else(|| panic!("{soname:?} is a member of an open set, and is not in the process"))
}

/// Two libraries that call each other and record nothing load as a set, where neither loads
/// alone; the set's symbols are found through the member that defines them and through the set,
/// and not in the global scope. The set's own object is a file of no directory.
#[test]
fn members_that_need_each_other_load_as_a_set_and_not_alone() {
    let l = Host.loader();
    let (x, y) = (toy("circle", "x"), toy("circle", "y"));
    for (soname, missing) in [(&x, "y_twice"), (&y, "x_base")] {
        let refused = alone_of(l, soname).expect_err("it uses a symbol of the other, which it does not record");
        assert!(
            matches!(&refused, LoadFailure::NotLoaded { reason, .. } if reason.ends_with(&format!("undefined symbol: {missing}"))),
            "{refused:?}"
        );
        assert!(l.in_process(soname).is_none(), "a failed load leaves nothing");
    }

    let set = set_of(l, &[&x, &y]).expect("the two resolve against each other");
    let (x, y) = (member(l, &x), member(l, &y));
    assert_eq!(int_of(l, x, c"x_fn"), 16, "x calls y, which calls x: (3 * 2) + 10");
    assert_eq!(l.symbol(set, c"x_fn"), l.symbol(x, c"x_fn"), "the set finds what a member defines");
    assert_eq!(l.symbol(set, c"y_twice"), l.symbol(y, c"y_twice"));
    assert_eq!(l.symbol(y, c"x_fn"), None, "a member's token does not reach the other member");
    assert_eq!([c"x_fn", c"x_base", c"y_twice"].map(|name| l.global_symbol(name)), [None; 3], "nothing entered the global scope");

    let own = l.object_of(set);
    assert!(own != l.object_of(x) && own != l.object_of(y));
    let file = l.file_of(own).expect("the set's own object has a name");
    assert!(file.starts_with("/proc/self/fd"), "{file:?}");
}

/// A library outside the set that uses a name a member defines gets its own dependency's
/// definition, whether it was loaded before the set or after. The same set opened `GLOBAL`
/// gives a later bystander the member's definition: the difference the local scope makes.
#[test]
fn a_set_keeps_its_names_from_a_bystander_and_a_global_set_does_not() {
    let l = Host.loader();
    let before = alone_of(l, &toy("scope", "before")).expect("a bystander records what it needs");
    assert_eq!(int_of(l, before, c"bystander_answer"), 2, "its own dependency's definition");

    let (m, n) = (toy("scope", "m"), toy("scope", "n"));
    set_of(l, &[&m, &n]).expect("the set");
    assert_eq!(int_of(l, member(l, &m), c"m_fn"), 41, "the member uses its own definition: 40 + 1");
    let after = alone_of(l, &toy("scope", "after")).expect("a bystander records what it needs");
    assert_eq!((int_of(l, before, c"bystander_answer"), int_of(l, after, c"bystander_answer")), (2, 2));
    assert_eq!(l.global_symbol(c"clash_answer"), None);

    let (m, n) = (toy("global", "m"), toy("global", "n"));
    // SAFETY: as `set_of`; a bystander's use of this member's `clash_answer` in place of its
    // own dependency's is what the test looks at, and both are `int f(void)`.
    unsafe { l.open_set(&[&m, &n], LoadFlags::NOW | LoadFlags::GLOBAL) }.expect("the set, global");
    let exposed = alone_of(l, &toy("global", "after")).expect("a bystander records what it needs");
    assert_eq!(int_of(l, exposed, c"bystander_answer"), 1, "the global scope is searched before a library's own dependencies");
    assert_eq!(int_of(l, after, c"bystander_answer"), 2, "a library bound earlier keeps what it found");
}

/// A library loaded alone first is the same object as a member of a set, and a member the set
/// loaded is what a later `open` of it answers.
#[test]
fn a_member_already_loaded_alone_joins_as_the_object_it_is() {
    let l = Host.loader();
    let (a, base) = (toy("alone", "a"), toy("alone", "base"));
    let first = alone_of(l, &base).expect("it needs nothing");
    let (object, b_fn) = (l.object_of(first), l.symbol(first, c"b_fn"));

    set_of(l, &[&a, &base]).expect("the set");
    assert_eq!(l.object_of(member(l, &base)), object);
    assert_eq!(l.symbol(member(l, &base), c"b_fn"), b_fn);
    assert_eq!(int_of(l, member(l, &a), c"a_fn"), 101, "the other member uses the object that was there");

    let later = alone_of(l, &a).expect("a member the set loaded is in the process");
    assert_eq!(l.object_of(later), l.object_of(member(l, &a)));
}

/// Two sets with one member in common each resolve against it, and their other members do not
/// see each other; the shared member is one object.
#[test]
fn two_sets_share_a_member_and_see_only_their_own_members() {
    let l = Host.loader();
    let (a, t, base) = (toy("overlap", "a"), toy("overlap", "t"), toy("overlap", "base"));
    let first = set_of(l, &[&a, &base]).expect("the first set");
    let shared = l.object_of(member(l, &base));
    let second = set_of(l, &[&t, &base]).expect("the second set");

    assert_ne!(first, second);
    assert_eq!(l.object_of(member(l, &base)), shared);
    assert_eq!((int_of(l, member(l, &a), c"a_fn"), int_of(l, member(l, &t), c"t_fn")), (101, 1001));
    assert_eq!(int_of(l, member(l, &t), c"t_sees_a"), 0, "the second set's member does not see the first's");
    assert_eq!((l.symbol(first, c"t_fn"), l.symbol(second, c"a_fn")), (None, None));
    assert!(l.symbol(first, c"b_fn").is_some() && l.symbol(first, c"b_fn") == l.symbol(second, c"b_fn"));
    assert_eq!([c"a_fn", c"b_fn", c"t_fn"].map(|name| l.global_symbol(name)), [None; 3]);
}

/// A member found nowhere is the one the failure names, and nothing is loaded; a set a file
/// short names its first member, with the linker's text; and the set then opens whole, on the
/// descriptor number the failed attempts gave back.
#[test]
fn a_missing_member_names_itself_and_a_failed_set_leaves_nothing() {
    let l = Host.loader();
    let (a, base) = (toy("missing", "a"), toy("missing", "base"));
    let nobody_has = c"libworldtests_missing_none.so.9";

    let short = set_of(l, &[&a]).expect_err("the member uses a file the list leaves out");
    assert!(
        matches!(&short, LoadFailure::NotLoaded { soname, reason } if *soname == a && reason.ends_with("undefined symbol: who")),
        "{short:?}"
    );

    for members in [[&*a, &*base, nobody_has], [nobody_has, &*a, &*base], [&*a, nobody_has, &*base]] {
        let absent = set_of(l, &members).expect_err("no directory holds one member");
        let text = "libworldtests_missing_none.so.9: cannot open shared object file: No such file or directory";
        assert!(
            matches!(&absent, LoadFailure::Absent { soname, reason } if soname.as_c_str() == nobody_has && reason == text),
            "{absent:?}"
        );
        assert_eq!(absent.to_string(), text);
        assert!(l.in_process(&a).is_none() && l.in_process(&base).is_none(), "a failed set leaves nothing loaded");
    }

    let set = set_of(l, &[&a, &base]).expect("the set without the member nobody has");
    assert_eq!(int_of(l, set, c"a_fn"), 101);
}

/// A kernel that counts the resources kept through it, and makes every call but one.
#[derive(Clone, Default)]
struct Counting {
    kept: Arc<AtomicUsize>,
    without: Option<RawCall>,
}
impl SiteObserver for Counting {}
// SAFETY: every call is the real one, or is refused instead of made.
unsafe impl Kernel for Counting {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, call: RawCall) -> bool {
        Some(call) != self.without
    }
    fn leak(&self, resource: Leaked<'_>) {
        assert!(matches!(resource, Leaked::Fd(_)), "{resource:?}");
        self.kept.fetch_add(1, Ordering::Relaxed);
    }
}

/// A second set is another object, whose members are loaded: each set's descriptor stays open,
/// so the second set's path under `/proc/self/fd` is its own. A list asked for again is the set
/// already open, and makes no second descriptor; the same members in another order are another
/// set. The kernel is told of each descriptor kept.
#[test]
fn a_second_set_is_another_object_and_a_list_asked_for_again_is_the_same_set() {
    let k = Counting::default();
    let w = Host::with_kernel(k.clone());
    let l = w.loader();
    let (x, y, a, base) = (toy("second", "x"), toy("second", "y"), toy("second", "a"), toy("second", "base"));

    let first = set_of(l, &[&x, &y]).expect("the first set");
    assert_eq!(k.kept.load(Ordering::Relaxed), 1);
    let second = set_of(l, &[&a, &base]).expect("the second set");
    assert_eq!(k.kept.load(Ordering::Relaxed), 2);
    assert_ne!(first, second);
    assert_ne!(l.object_of(first), l.object_of(second));
    assert_ne!(l.file_of(l.object_of(first)), l.file_of(l.object_of(second)), "each is named by its own descriptor");
    assert_eq!(int_of(l, member(l, &a), c"a_fn"), 101, "the second set's members were loaded");

    assert_eq!(set_of(l, &[&x, &y]).expect("the first set again"), first);
    assert_eq!(set_of(Host.loader(), &[&a, &base]).expect("the second set again, through another kernel"), second);
    assert_eq!(k.kept.load(Ordering::Relaxed), 2, "a list asked for again opens nothing");

    let reordered = set_of(l, &[&y, &x]).expect("the first set's members, the other way round");
    assert_ne!(reordered, first);
    assert_eq!(k.kept.load(Ordering::Relaxed), 3);
    assert_eq!(l.object_of(member(l, &x)), l.object_of(l.in_process(&x).expect("loaded")), "its members are the objects already there");
}

/// A forked child calls into a set its parent opened, finds the set again by its list, and opens
/// a set of its own.
#[test]
fn a_forked_child_uses_its_parents_set_and_opens_another() {
    let l = Host.loader();
    let (x, y, a, base) = (toy("fork", "x"), toy("fork", "y"), toy("fork", "a"), toy("fork", "base"));
    let set = set_of(l, &[&x, &y]).expect("the parent's set");
    // SAFETY: the child calls the dynamic linker, whose lock glibc resets in a child, and the
    // loader's own state, which takes no lock; it then `_exit`s without unwinding.
    let pid = unsafe { libc::fork() };
    assert!(pid >= 0, "fork failed");
    if pid == 0 {
        let in_child = catch_unwind(AssertUnwindSafe(|| {
            let inherited = int_of(l, member(l, &x), c"x_fn") == 16 && set_of(l, &[&x, &y]).ok() == Some(set);
            let own = set_of(l, &[&a, &base]).is_ok_and(|own| own != set && int_of(l, own, c"a_fn") == 101);
            inherited && own
        }));
        // SAFETY: ends the child at once, as a forked child of a threaded process must.
        unsafe { libc::_exit(if matches!(in_child, Ok(true)) { 0 } else { 1 }) };
    }
    let mut status = 0;
    for _ in 0..500 {
        // SAFETY: `pid` is this process's child; `status` is writable.
        if unsafe { libc::waitpid(pid, &raw mut status, libc::WNOHANG) } == pid {
            assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0, "the child's set did not answer: status {status:#x}");
            assert!(l.in_process(&a).is_none(), "the child's own set is the child's");
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    // SAFETY: `pid` is this process's own child, unreaped.
    unsafe { libc::kill(pid, libc::SIGKILL) };
    panic!("the child did not finish in 5 s");
}

/// Where two members define one name, the first listed is the definition for every member, the
/// later definer included; a lookup through the later definer's own token still finds its own.
#[test]
fn the_first_member_listed_that_defines_a_name_wins_for_every_member() {
    let l = Host.loader();
    let (a, rival, base) = (toy("rival_first", "a"), toy("rival_first", "rival"), toy("rival_first", "base"));
    let set = set_of(l, &[&a, &rival, &base]).expect("the set, the rival before the base");
    assert_eq!(text_of(l, member(l, &a), c"a_asks"), "rival");
    assert_eq!(text_of(l, set, c"who"), "rival");
    assert_eq!(text_of(l, member(l, &base), c"who"), "base", "the later definer's own token finds its own definition");

    let (a, rival, base) = (toy("base_first", "a"), toy("base_first", "rival"), toy("base_first", "base"));
    let set = set_of(l, &[&a, &base, &rival]).expect("the set, the base before the rival");
    assert_eq!(text_of(l, member(l, &a), c"a_asks"), "base");
    assert_eq!(text_of(l, member(l, &rival), c"rival_asks"), "base", "the rival's call of its own `who` reaches the first listed");
    assert_eq!(text_of(l, set, c"who"), "base");
    assert_eq!(text_of(l, member(l, &rival), c"who"), "rival");
}

/// A reference is resolved when its object is first loaded: a library with an optional use of a
/// name, loaded alone, found none, and a set it joins later does not change that. Loaded first
/// by the set, it finds the other member's.
#[test]
fn a_member_loaded_alone_first_keeps_what_it_found_missing() {
    let l = Host.loader();
    let (weak, base) = (toy("weak_alone", "weak"), toy("weak_alone", "base"));
    let alone = alone_of(l, &weak).expect("an optional use needs no definition");
    assert_eq!(int_of(l, alone, c"weak_sees_who"), 0);
    set_of(l, &[&weak, &base]).expect("the set");
    assert_eq!(l.object_of(member(l, &weak)), l.object_of(alone));
    assert_eq!(int_of(l, alone, c"weak_sees_who"), 0, "joining a set resolves nothing again");

    let (weak, base) = (toy("weak_set", "weak"), toy("weak_set", "base"));
    set_of(l, &[&weak, &base]).expect("the set");
    assert_eq!(int_of(l, member(l, &weak), c"weak_sees_who"), 1);
}

/// A loader double whose sets open and whose members are found nowhere afterwards.
#[derive(Clone)]
struct ForgetsItsMembers(Issuer);
// SAFETY: it answers no address: every lookup keeps the contract's default, `None`.
unsafe impl Loader for ForgetsItsMembers {
    unsafe fn open_set(&self, _: &[&CStr], _: LoadFlags) -> Result<Library, LoadFailure> {
        Ok(Library::new(2, self.0))
    }
    fn main_program(&self) -> Library {
        Library::new(1, self.0)
    }
    fn object_of(&self, lib: Library) -> LoadedObject {
        assert_eq!(lib.issuer(), self.0, "a token of another world");
        LoadedObject::new(lib.raw(), self.0, None)
    }
    fn is_undefined_at(&self, _: NonNull<c_void>) -> bool {
        false
    }
    fn link_map(&self) -> Vec<LoadedObject> {
        vec![self.object_of(self.main_program()), LoadedObject::new(2, self.0, None)]
    }
}

/// An open set passes the set's coherence rule on `Host` and on `parts! {}`, and a double whose
/// members are not in the process afterwards is named.
#[test]
fn an_open_set_is_coherent_and_a_set_whose_members_are_not_loaded_is_not() {
    let (x, y) = (toy("coherent", "x"), toy("coherent", "y"));
    let members = [&*x, &*y];
    let host = Host.loader();
    loader_set_coherence(host, set_of(host, &members).expect("the set"), &members).expect("Host's set is coherent");
    let composed = parts! {};
    let l = composed.loader();
    loader_set_coherence(l, set_of(l, &members).expect("the set"), &members).expect("parts!'s set is coherent");

    let double = ForgetsItsMembers(Issuer::fresh());
    let broken = loader_set_coherence(&double, set_of(&double, &members).expect("the double's set"), &members).expect_err("no member is loaded");
    assert_eq!(broken.rule(), 9);
    assert_eq!(broken.what(), "`in_process(\"libworldtests_coherent_x.so.1\")` answers `None` for a member of an open set");
}

/// Refuses a set that lists the member it names, with the failure beside it.
struct RefusingSetsOf(&'static str, &'static str);
impl Observer for RefusingSetsOf {
    fn enter(&self, call: &TypedCall<'_>) -> Verdict {
        let lists = call.entry() == "loader.open_set" && call.to_string().contains(&format!("{:?}", self.0));
        if lists { call.refusal(self.1) } else { Verdict::Run }
    }
}

/// A test sees a set's members in the call it is told of, and refuses by member. A refused set
/// answers as a refused `open` of its first member, loads nothing, and leaves the sets that do
/// not list the member alone.
#[test]
fn a_set_is_refused_by_a_member_it_lists_and_answers_for_its_first() {
    let (x, y) = (toy("refused", "x"), toy("refused", "y"));
    let w = observed! { observer: RefusingSetsOf("libworldtests_refused_y.so.1", "ENOENT") };
    let absent = set_of(w.loader(), &[&x, &y]).expect_err("refused");
    assert!(matches!(&absent, LoadFailure::Absent { soname, .. } if *soname == x), "{absent:?}");
    assert_eq!(
        absent.to_string(),
        "libworldtests_refused_x.so.1: cannot open shared object file: No such file or directory (os error 2)"
    );
    assert!(w.loader().in_process(&x).is_none() && w.loader().in_process(&y).is_none());
    let other = set_of(w.loader(), &[c"libm.so.6", c"libc.so.6"]).expect("a set that does not list the member");
    assert!(w.loader().symbol(other, c"cos").is_some());

    let w = observed! { observer: RefusingSetsOf("libworldtests_refused_x.so.1", "EACCES") };
    let unread = set_of(w.loader(), &[&x, &y]).expect_err("refused");
    assert!(matches!(&unread, LoadFailure::NotLoaded { soname, .. } if *soname == x), "{unread:?}");
}

/// What a set answers where its memory file cannot be made, or the dynamic linker is not
/// admitted: `NotLoaded` of its first member, saying which, with nothing loaded and nothing kept.
#[test]
fn a_set_whose_memory_file_or_linker_is_refused_says_which() {
    let (x, y) = (toy("denied", "x"), toy("denied", "y"));
    for (without, said) in [
        (RawCall::MemfdCreate, "the set's list object could not be made in a memory file (memfd_create): "),
        (RawCall::Write, "the set's list object could not be made in a memory file (write): "),
        (RawCall::Fcntl, "the set's list object could not be made in a memory file (fcntl): "),
        (RawCall::DynamicLinker, "cannot open shared object file: "),
    ] {
        let k = Counting {
            without: Some(without),
            ..Counting::default()
        };
        let w = Host::with_kernel(k.clone());
        let refused = set_of(w.loader(), &[&x, &y]).expect_err("not admitted");
        let LoadFailure::NotLoaded { soname, reason } = &refused else { panic!("{refused:?}") };
        assert_eq!(*soname, x);
        let rest = reason.strip_prefix("libworldtests_denied_x.so.1: ").and_then(|rest| rest.strip_prefix(said));
        assert!(rest.is_some_and(|error| error.contains(&format!("does not admit the real `{without}`"))), "{reason}");
        assert_eq!(k.kept.load(Ordering::Relaxed), 0);
        assert!(Host.loader().in_process(&x).is_none());
    }
    let refused = set_of(Host.loader(), &[]).expect_err("a set has a member");
    assert_eq!(
        refused,
        LoadFailure::NotLoaded {
            soname: CString::default(),
            reason: "a library set has no member".into()
        }
    );
}

/// A sandbox denies a set under the set's own entry or the loader's name, and its panic lists
/// the members; denying `loader.open` denies no set, which is told as itself.
#[test]
fn a_sandbox_denies_a_set_by_its_own_entry_and_shows_its_members() {
    let denied = |names: &'static [&'static str]| {
        let w = parts! { kernel: Sandbox::denying(names) };
        catch_unwind(AssertUnwindSafe(|| set_of(w.loader(), &[c"libm.so.6", c"libc.so.6"]).map(drop))).map_err(|panic| panic_text(&*panic))
    };
    let text = "sandboxed: loader.open_set([\"libm.so.6\", \"libc.so.6\"], LoadFlags(NOW))";
    assert_eq!(denied(&["loader.open_set"]), Err(text.to_owned()));
    assert_eq!(denied(&["loader"]), Err(text.to_owned()));
    assert_eq!(
        denied(&["loader.open", "fs", "os"]),
        Ok(Ok(())),
        "a set is not an `open`, and its memory file is no call of the `os` part"
    );
}

/// The kernel's refusal of a set's descriptor limit is the set's failure, not a panic.
#[test]
fn a_set_refused_for_want_of_descriptors_is_not_loaded() {
    struct Full;
    impl Observer for Full {
        fn enter(&self, call: &TypedCall<'_>) -> Verdict {
            if call.entry() == "loader.open_set" { call.refusal("EMFILE") } else { Verdict::Run }
        }
    }
    let w = observed! { observer: Full };
    let refused = set_of(w.loader(), &[c"libm.so.6", c"libc.so.6"]).expect_err("refused");
    let expected = io::Error::from_raw_os_error(libc::EMFILE);
    assert_eq!(refused.to_string(), format!("libm.so.6: cannot open shared object file: {expected}"));
}
