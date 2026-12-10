//! Checks any world's answers against the contract's rules.
//!
//! A test double or a simulator runs the same checks the reference implementation does:
//! [`loader_coherence`] for a `Loader`, and [`fds_truncation`] for a `Net`'s cut `recv_fds`.
//!
//! ```
//! use worldports::{World, conformance::loader_coherence};
//! # use worldports::{Issuer, Library, LoadedObject, Loader};
//! # #[derive(Clone)]
//! # struct Nothing(Issuer);
//! # // SAFETY: it answers no address.
//! # unsafe impl Loader for Nothing {
//! #     fn main_program(&self) -> Library { Library::new(0, self.0) }
//! #     #[track_caller]
//! #     fn object_of(&self, lib: Library) -> LoadedObject {
//! #         assert_eq!(lib.issuer(), self.0, "a token of another world");
//! #         LoadedObject::new(0, self.0, None)
//! #     }
//! #     fn is_undefined_at(&self, _: core::ptr::NonNull<core::ffi::c_void>) -> bool { false }
//! # }
//! # let loader = Nothing(Issuer::fresh());
//! // A loader that loads nothing: rules 5 and 8 are the ones it can break.
//! loader_coherence(&loader, None).expect("the loader is coherent");
//! ```

use core::{ffi::CStr, time::Duration};
use std::{
    format, io,
    panic::{AssertUnwindSafe, catch_unwind},
    string::String,
};

use thiserror::Error;

use crate::{Clock, FdsTruncated, Issuer, Library, LoadedObject, Loader, MemfdFlags, Net, Os, ReceivedFdOf, World};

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

/// How a `Net`'s `recv_fds` answered a message cut to fewer descriptors than were sent, when it
/// answered other than the contract says.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum CutIncoherence {
    /// A call setting the cut up (`unix_seqpacket_pair`, `memfd_create`, `send_fds`) failed, or the
    /// send did not go within the second.
    #[error("setting up the cut: {0}")]
    Setup(#[source] io::Error),
    /// `recv_fds` answered `Ok` for two descriptors into room for one; `Ok(None)` is 0 and 0.
    #[error("`recv_fds` answered Ok(({bytes}, {fds} descriptors)) for two descriptors into room for one, not `FdsTruncated`")]
    NotCut {
        /// The bytes it answered.
        bytes: usize,
        /// The descriptors it answered.
        fds: usize,
    },
    /// The error carries no `FdsTruncated<Net::ReceivedFd>`: a part forwarding to another part's
    /// `recv_fds` that leaves the inner part's cut unchanged answers this.
    #[error(
        "`recv_fds`'s error carries no `FdsTruncated` of the part's own `Net::ReceivedFd`, so a caller's downcast misses it (a part forwarding `recv_fds` makes the cut its own with `FdsTruncated::rewrap`): {0}"
    )]
    NotOwn(#[source] io::Error),
    /// The cut holds other than the 3 bytes and 1 descriptor that arrived.
    #[error("the cut holds {bytes} bytes and {fds} descriptors, not the 3 bytes and 1 descriptor that arrived")]
    Miscounted {
        /// The bytes the cut holds.
        bytes: usize,
        /// The descriptors the cut holds.
        fds: usize,
    },
}

/// Checks that a world's `recv_fds` answers a cut message with the part's own received
/// descriptors.
///
/// It sends a memfd twice with 3 bytes over a [`unix_seqpacket_pair`](Net::unix_seqpacket_pair)
/// and receives with room for one, waiting at most a second. The answer must be an `io::Error`
/// carrying `FdsTruncated<Net::ReceivedFd>` with the 3 bytes and the 1 descriptor that arrived,
/// which is what a caller downcasts to by its world's [`ReceivedFdOf`]. A
/// part wrapping another breaks it by forwarding the inner part's error without
/// [`FdsTruncated::rewrap`].
///
/// # Errors
///
/// What `recv_fds` answered other than the contract says, as a [`CutIncoherence`].
pub fn fds_truncation<W: World>(w: &W) -> Result<(), CutIncoherence> {
    let (net, deadline) = (w.net(), w.clock().now() + Duration::from_secs(1));
    let (a, b) = net.unix_seqpacket_pair().map_err(CutIncoherence::Setup)?;
    let fd = w.os().memfd_create(c"fds-truncation", MemfdFlags::CLOEXEC).map_err(CutIncoherence::Setup)?;
    let sent = net.send_fds_by(&a, &[&fd, &fd], b"two", deadline).map_err(CutIncoherence::Setup)?;
    if sent.is_none() {
        return Err(CutIncoherence::Setup(io::ErrorKind::TimedOut.into()));
    }
    let mut buf = [0u8; 8];
    let e = match net.recv_fds_by(&b, &mut buf, 1, deadline) {
        Ok(Some((bytes, fds))) => return Err(CutIncoherence::NotCut { bytes, fds: fds.len() }),
        Ok(None) => return Err(CutIncoherence::NotCut { bytes: 0, fds: 0 }),
        Err(e) => e,
    };
    let Some(cut) = e.get_ref().and_then(|e| e.downcast_ref::<FdsTruncated<ReceivedFdOf<W>>>()) else {
        return Err(CutIncoherence::NotOwn(e));
    };
    if cut.bytes != 3 || cut.fds.len() != 1 {
        return Err(CutIncoherence::Miscounted { bytes: cut.bytes, fds: cut.fds.len() });
    }
    Ok(())
}

/// `Ok` when `holds`, else rule `rule` broken, described by `what`.
fn check(rule: u8, holds: bool, what: impl FnOnce() -> String) -> Result<(), Incoherence> {
    if holds { Ok(()) } else { Err(Incoherence { rule, what: what() }) }
}
