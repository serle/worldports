//! `loader_coherence` and the set checks: any loader against `Loader`'s coherence rules.

use core::ffi::CStr;
use std::{
    format,
    panic::{AssertUnwindSafe, catch_unwind},
    string::String,
};

use thiserror::Error;

use super::{Breach, case::Case};
use crate::{Issuer, Library, LoadFailure, LoadFlags, LoadedObject, Loader, World};

/// A library the loader holds and a symbol its own object defines: what [`loader_coherence`]
/// looks up to check the rules that need a definition (1, 2, 3, 4, 6 and 7).
#[derive(Clone, Copy, Debug)]
pub struct LoaderProbe<'a> {
    /// A library the loader issued.
    pub library: Library,
    /// A symbol defined in `library`'s own object, not only in a dependency.
    pub defined: &'a CStr,
    /// The version node `defined` is defined at, when it is versioned: rule 4 is checked on it.
    pub version: Option<&'a CStr>,
    /// The soname `library` was opened or found by: rule 2's clause that `in_process(soname)`
    /// names the same object is checked on it.
    pub soname: Option<&'a CStr>,
}

/// A set of libraries the loader opened and the members it was opened from: what
/// [`loader_set_coherence`] looks at, for a caller that runs it from the list
/// ([`Served::loader_set`](super::Served::loader_set)).
#[derive(Clone, Copy, Debug)]
pub struct LoaderSet<'a> {
    /// What `Loader::open_set(members, ..)` answered.
    pub library: Library,
    /// The members the set was opened from, in the order given.
    pub members: &'a [&'a CStr],
}

/// A rule of [`Loader`]'s `# Coherence` a loader broke, with what it answered.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("Loader coherence rule {rule}: {what}")]
pub struct Incoherence {
    rule: u8,
    what: String,
}

impl Incoherence {
    /// Returns the number of the rule broken, as `Loader`'s `# Coherence` numbers it.
    #[must_use]
    pub const fn rule(&self) -> u8 {
        self.rule
    }
    /// Returns what the loader answered, in words.
    #[must_use]
    pub fn what(&self) -> &str {
        &self.what
    }
}

/// Checks `loader`'s answers against `Loader`'s coherence rules.
///
/// With no probe it checks the rules any loader can break: the main program is the first object
/// of the link map and has no file name (5), `issuer()` is the id on the main program's token,
/// and a token another world issued is refused with a panic by `symbol`, `versioned_symbol`,
/// `object_of` and `file_of` (8). With a probe it also looks
/// the defined symbol up and checks the rules about definitions (1, 2, 3, 4, 6, 7), and, given
/// the probe's soname, that `in_process` finds the library again (2).
///
/// Rule 8 is checked by catching each refusal's panic, so the panic hook prints each one; a
/// loader that declines a foreign token without panicking (answering `None`) breaks the rule.
///
/// # Errors
///
/// The first rule broken, as an [`Incoherence`].
///
/// # Examples
///
/// ```
/// use worldports::{World, conformance::loader_coherence};
/// # use worldports::{Issuer, Library, LoadedObject, Loader};
/// # #[derive(Clone)]
/// # struct Nothing(Issuer);
/// # // SAFETY: it answers no address.
/// # unsafe impl Loader for Nothing {
/// #     fn main_program(&self) -> Library { Library::new(0, self.0) }
/// #     #[track_caller]
/// #     fn object_of(&self, lib: Library) -> LoadedObject {
/// #         assert_eq!(lib.issuer(), self.0, "a token of another world");
/// #         LoadedObject::new(0, self.0, None)
/// #     }
/// #     fn is_undefined_at(&self, _: core::ptr::NonNull<core::ffi::c_void>) -> bool { false }
/// # }
/// # let loader = Nothing(Issuer::fresh());
/// // A loader that loads nothing: rules 5 and 8 are the ones it can break.
/// loader_coherence(&loader, None).expect("the loader is coherent");
/// ```
pub fn loader_coherence<L: Loader>(loader: &L, probe: Option<LoaderProbe<'_>>) -> Result<(), Incoherence> {
    let main = loader.main_program();
    check(8, loader.issuer() == main.issuer(), || {
        format!(
            "`Loader::issuer` answers {:?}, but `main_program`'s token carries {:?}: a loader overrides both or neither",
            loader.issuer(),
            main.issuer()
        )
    })?;
    let main_object = loader.object_of(main);
    let map = loader.link_map();
    check(5, map.first() == Some(&main_object), || {
        format!("the link map begins {:?}, not the main program {main_object:?}", map.first())
    })?;
    check(5, loader.file_of(main_object).is_none(), || {
        format!("the main program has the file name {:?}", loader.file_of(main_object))
    })?;

    let foreign = Library::new(main.raw(), Issuer::fresh());
    let foreign_object = LoadedObject::new(main_object.raw(), foreign.issuer(), main_object.name());
    let refuses = |call: &str, answer: &dyn Fn()| check(8, catch_unwind(AssertUnwindSafe(answer)).is_err(), || format!("`{call}` answered a token of another world"));
    refuses("symbol", &|| {
        let _ = loader.symbol(foreign, c"main");
    })?;
    refuses("versioned_symbol", &|| {
        let _ = loader.versioned_symbol(foreign, c"main", c"V");
    })?;
    refuses("object_of", &|| {
        let _ = loader.object_of(foreign);
    })?;
    refuses("file_of", &|| {
        let _ = loader.file_of(foreign_object);
    })?;

    let Some(probe) = probe else { return Ok(()) };
    let object = loader.object_of(probe.library);
    check(2, loader.object_of(probe.library) == object, || "two `object_of` answers for one library differ".into())?;
    if let Some(soname) = probe.soname {
        let found = loader.in_process(soname).map(|lib| loader.object_of(lib));
        check(2, found == Some(object), || {
            format!("`in_process({soname:?})` answers {found:?}, not the object the library was opened as, {object:?}")
        })?;
    }
    check(5, map.contains(&object) || loader.link_map().contains(&object), || {
        format!("{object:?} is not in the link map: a loader that opens libraries overrides `Loader::link_map` to list each one it opened")
    })?;
    let Some(at) = loader.symbol(probe.library, probe.defined) else {
        return Err(Incoherence {
            rule: 1,
            what: format!("the probe's symbol {:?} is not found in its library", probe.defined),
        });
    };
    check(1, loader.object_at(at) == Some(object), || {
        format!("{:?} is at {at:p}, in {:?}, not in {object:?}", probe.defined, loader.object_at(at))
    })?;
    check(6, !loader.is_undefined_at(at), || format!("the definition of {:?} reads as undefined", probe.defined))?;
    if let Some(file) = loader.mapped_file_at(at) {
        check(7, file.is_absolute(), || format!("the file mapped over {:?} is {file:?}, not absolute", probe.defined))?;
    }
    if let Some(global) = loader.global_symbol(probe.defined) {
        check(3, loader.object_at(global).is_some_and(|o| loader.link_map().contains(&o)), || {
            format!("the global {:?} is in no object of the link map", probe.defined)
        })?;
    }
    if let Some(version) = probe.version {
        check(4, loader.versioned_symbol(probe.library, probe.defined, version) == Some(at), || {
            format!("{:?} at {version:?} is not the definition `symbol` found", probe.defined)
        })?;
    }
    check(4, loader.versioned_symbol(probe.library, probe.defined, c"WORLDPORTS_NO_SUCH_NODE").is_none(), || {
        format!("{:?} was answered at a version node no object defines", probe.defined)
    })?;
    Ok(())
}

/// Checks an open set against `Loader`'s coherence rule 9: `set` is what `open_set(members)`
/// answered.
///
/// Every member is in the process and in the link map, and the set's own object is in the link
/// map and is none of theirs. A world that opens sets runs it after each kind of set it serves.
///
/// # Errors
///
/// The rule broken, as an [`Incoherence`].
pub fn loader_set_coherence<L: Loader>(loader: &L, set: Library, members: &[&CStr]) -> Result<(), Incoherence> {
    let own = loader.object_of(set);
    let map = loader.link_map();
    check(9, map.contains(&own), || format!("the set's own object {own:?} is not in the link map"))?;
    for member in members {
        let Some(found) = loader.in_process(member).map(|lib| loader.object_of(lib)) else {
            return Err(Incoherence {
                rule: 9,
                what: format!("`in_process({member:?})` answers `None` for a member of an open set"),
            });
        };
        check(9, found != own, || format!("the member {member:?} is the set's own object {own:?}"))?;
        check(9, map.contains(&found), || format!("the member {member:?}, {found:?}, is not in the link map"))?;
    }
    Ok(())
}

/// [`loader_coherence`] as the list runs it: on the world's loader, with the caller's probe.
pub(super) fn loader_coherence_listed<W: World>(w: &W, probe: LoaderProbe<'_>) -> Result<(), Breach> {
    loader_coherence(w.loader(), Some(probe)).map_err(|source| Breach::Incoherent { case: "loader_coherence", source })
}

/// [`loader_set_coherence`] as the list runs it: on the world's loader, with the caller's set.
pub(super) fn loader_set_coherence_listed<W: World>(w: &W, set: LoaderSet<'_>) -> Result<(), Breach> {
    loader_set_coherence(w.loader(), set.library, set.members).map_err(|source| Breach::Incoherent { case: "loader_set_coherence", source })
}

/// A soname no world serves: the member the missing-member case lists.
const NOBODY_HAS: &CStr = c"libworldports-conformance-none.so.9";

/// Checks what any loader answers for a set it cannot open.
///
/// A set with a member nobody has is refused with a failure that names one of the listed members
/// and loads nothing, and so is an empty set, whose failure names none.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
#[expect(unsafe_code, reason = "sets that name no file any directory holds, so they load nothing")]
pub fn loader_set_missing_member<W: World>(w: &W) -> Result<(), Breach> {
    let (case, loader) = (Case::new("loader_set_missing_member", w.clock()), w.loader());
    let members = [c"libworldports-conformance-first.so.9", NOBODY_HAS];
    // SAFETY: no directory holds either file, so nothing is loaded and no initialiser runs.
    let answer = unsafe { loader.open_set(&members, LoadFlags::standard()) };
    let named = match &answer {
        Err(LoadFailure::Absent { soname, .. } | LoadFailure::NotLoaded { soname, .. }) => Some(soname.as_c_str()),
        _ => None,
    };
    case.ensure(named.is_some_and(|soname| members.contains(&soname)), "loader.open_set", || {
        format!("answered {answer:?} for a set with a member nobody has: not a failure naming a member")
    })?;
    for member in members {
        case.ensure(loader.in_process(member).is_none(), "loader.in_process", || {
            format!("finds {member:?} after the set that listed it failed")
        })?;
    }
    // SAFETY: a set with no member names no file, so nothing is loaded.
    let empty = unsafe { loader.open_set(&[], LoadFlags::standard()) };
    case.ensure(matches!(&empty, Err(LoadFailure::NotLoaded { soname, .. }) if soname.is_empty()), "loader.open_set", || {
        format!("answered {empty:?} for a set with no member, not `NotLoaded` with an empty soname")
    })
}

/// `Ok` when `holds`, else rule `rule` broken, described by `what`.
fn check(rule: u8, holds: bool, what: impl FnOnce() -> String) -> Result<(), Incoherence> {
    if holds { Ok(()) } else { Err(Incoherence { rule, what: what() }) }
}
