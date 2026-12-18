//! The dynamic linker part: `Loader` and its tokens.

use core::{
    ffi::{CStr, c_void},
    fmt,
    num::NonZeroU64,
    ptr::NonNull,
    sync::atomic::{AtomicU64, Ordering},
};
use std::{ffi::CString, path::PathBuf, string::String, vec, vec::Vec};

use thiserror::Error;

use super::LoadFlags;

/// A world's identity on the loader tokens it issues, unique within the process.
///
/// A token ([`Library`], [`LoadedObject`]) carries its issuer, so a loader refuses one another
/// world issued instead of reading a handle that is not its own. Each loader takes one
/// [`Issuer::fresh`] and puts it on every token it makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Issuer(NonZeroU64);

impl Issuer {
    /// Returns an id never handed out before in this process: a process-wide counter from 1,
    /// which makes no system call. The ids are unique within each process: a parent and its
    /// forked child each continue from the count at the fork, so an id is not unique across
    /// them.
    #[must_use]
    pub fn fresh() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        // Relaxed: the counter orders nothing but itself, and `fetch_add` hands each value out once.
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        Self(NonZeroU64::new(id).unwrap_or_else(|| unreachable!("2^64 ids are never handed out")))
    }

    /// The id of the stand-in loader's tokens: never one [`fresh`](Self::fresh) hands out.
    pub(crate) const STAND_IN: Self = Self(NonZeroU64::MAX);

    /// Returns the id as a number, for a diagnostic.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// Why a library could not be loaded.
///
/// `reason` is the loader's own text (glibc's `dlerror()`). It begins with the name the loader
/// was given, so `Display` prints it alone, not the soname twice.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum LoadFailure {
    /// No file of that name on the loader's search path (glibc: `"<soname>: cannot open shared
    /// object file: No such file or directory"`).
    #[error("{reason}")]
    Absent {
        /// The library's soname, as the caller gave it: of a set, the member found nowhere.
        soname: CString,
        /// Why, in the loader's words.
        reason: String,
    },
    /// A file was found and did not load: a missing dependency, a wrong ELF class, a failing
    /// initialiser, an undefined symbol.
    #[error("{reason}")]
    NotLoaded {
        /// The library's soname, as the caller gave it: of a set, its first member.
        soname: CString,
        /// Why, in the loader's words.
        reason: String,
    },
}

/// A loaded library: a token of the world that loaded it, `Copy`, never closed (a real
/// `dlopen` is not undone). A cache that outlives a call (a `static OnceLock`) may hold it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Library {
    raw: usize,
    issuer: Issuer,
}

/// An object in the process's link map (the main program, a library, a dependency), a *shared
/// object* in glibc's term: a token of the world that answered it, `Copy`. Two answers about one
/// object are equal.
///
/// The token never points into the loader's memory: it holds the object's identity and a copy of
/// its name taken when it was made, so it stays sound after the object is unloaded (`dlclose`),
/// and then still names the object it was made for.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct LoadedObject {
    raw: usize,
    issuer: Issuer,
    name: Option<&'static CStr>,
}

impl fmt::Debug for Library {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Library({:#x})", self.raw)
    }
}
impl fmt::Debug for LoadedObject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LoadedObject({:#x})", self.raw)
    }
}

impl Library {
    /// Returns the token for library `raw` (a world's own handle: `dlopen`'s, an index), issued
    /// by the loader whose id is `issuer`, so a token is never read by a loader that did not
    /// issue it.
    ///
    /// Making a token is safe; a loader answers only the tokens it issued, and refuses any
    /// other, however its `raw` was made.
    #[must_use]
    pub const fn new(raw: usize, issuer: Issuer) -> Self {
        Self { raw, issuer }
    }
    /// Returns the issuing world's handle.
    #[must_use]
    pub const fn raw(self) -> usize {
        self.raw
    }
    /// Returns the id of the loader that issued the token.
    #[must_use]
    pub const fn issuer(self) -> Issuer {
        self.issuer
    }
}

impl LoadedObject {
    /// Returns the token for loaded object `raw`, issued by the loader whose id is `issuer`, with
    /// the object's file name as the loader reports it.
    #[must_use]
    pub const fn new(raw: usize, issuer: Issuer, name: Option<&'static CStr>) -> Self {
        Self { raw, issuer, name }
    }
    /// Returns the issuing world's handle.
    #[must_use]
    pub const fn raw(self) -> usize {
        self.raw
    }
    /// Returns the object's file name as the loader reports it (`None` for the main program).
    #[must_use]
    pub const fn name(self) -> Option<&'static CStr> {
        self.name
    }
    /// Returns the id of the loader that issued the token.
    #[must_use]
    pub const fn issuer(self) -> Issuer {
        self.issuer
    }
}

/// The dynamic linker: loading libraries, finding their symbols, and reading the link map.
///
/// Its answers are tokens ([`Library`], [`LoadedObject`]) and addresses. A token is `Copy` and
/// never closed, so a process-wide cache can hold them (`World::cached`).
///
/// # Coherence
///
/// The answers of one loader describe one link map, so a caller may compare the answers of
/// different calls. For a loader `l`:
///
/// 1. **One object per definition.** If `l.symbol(lib, n)` or `l.versioned_symbol(lib, n, v)`
///    answers `a`, then `l.object_at(a)` is `Some(l.object_of(lib))` when `n` is defined in
///    `lib`'s own object. When `lib`'s object reaches `n` only through a dependency, it is the
///    dependency's object (`dlsym` searches dependencies).
/// 2. **One identity per object.** `object_of` for every `Library` naming one object, and
///    `object_at` for every address inside it, answer equal `LoadedObject`s. `in_process(soname)`
///    after a successful `open(soname)` names the same object.
/// 3. **The global scope is the link map in search order.** `global_symbol(n)` answers the
///    first object in [`link_map`](Self::link_map) order (preloads first) that defines `n`, and
///    only objects opened [`LoadFlags::GLOBAL`] or present at start-up take part.
/// 4. **Versioned lookups are exact.** `versioned_symbol(lib, n, v)` answers only a definition
///    of `n` at version node `v`; an object that exports `n` only unversioned answers `None`.
/// 5. **The main program is an object.** `object_of(main_program())` is in `link_map()`, first,
///    and `file_of` of it is `None`.
/// 6. **A definition is not undefined.** `is_undefined_at(a)` is `false` for any address a
///    lookup answered from a definition; it is `true` only for an executable's canonical PLT
///    entry.
/// 7. **The mapped file belongs to the object.** `mapped_file_at(a)` names the file of
///    `object_at(a)`'s mapping, absolute.
/// 8. **Tokens are the issuer's.** A token is answered only by the loader whose
///    [`issuer`](Self::issuer) it carries, and `issuer()` is the id on the loader's own tokens,
///    `main_program().issuer()` among them. Any other loader refuses it loudly: it panics, or
///    declines and fails the test.
/// 9. **A set's members are in the process.** After `open_set(members)` answers `Ok(set)`,
///    `in_process(m)` names an object for every member `m`, the one an `open(m)` before or after
///    names. `object_of(set)` is the set's own object, which is none of its members' and is in
///    [`link_map`](Self::link_map) with them; `symbol(set, n)` answers the definition of the
///    first member in listed order that defines `n`.
///
/// # Safety
///
/// A program calls the addresses a loader answers: it casts one to the function or static type
/// the name is declared with and calls it or reads it, in safe code once the cast is written. So
/// an implementation promises, for every address that [`symbol`](Self::symbol),
/// [`versioned_symbol`](Self::versioned_symbol), [`global_symbol`](Self::global_symbol) and
/// [`global_versioned_symbol`](Self::global_versioned_symbol) answer:
///
/// - **A real definition:** it is the definition of that name (at that version) in the library
///   the token names, a dependency of it, or the global scope, as the call asks, with the type
///   and ABI the library declares for the name; for a thread-local symbol, the calling thread's
///   instance;
/// - **Live:** a definition that is not thread-local stays valid for as long as a token of its
///   library may be used, which is the rest of the process, since a [`Library`] is never closed;
///   a thread-local one is the calling thread's instance, valid only while that thread lives.
///
/// A loader that has no such definition answers `None`, never a placeholder address. A double
/// may answer the address of a function or static of its own, if it has the declared type and
/// ABI: it then *is* that name's definition for the program. The tokens that
/// [`in_process`](Self::in_process), [`open`](Self::open) and [`open_set`](Self::open_set) answer
/// name libraries for which these promises hold. Forwarding every lookup to the real dynamic linker keeps them.
#[expect(unsafe_code, reason = "a contract: the `# Safety` section states what an implementation promises")]
pub unsafe trait Loader: Send + Sync + Sized + Clone {
    /// Returns the id this loader puts on every token it makes, the one rule 8 checks against.
    ///
    /// It is cheap: it makes no call to the linker. The default asks
    /// [`main_program`](Self::main_program); a loader whose `main_program` is not cheap
    /// overrides it.
    #[inline]
    fn issuer(&self) -> Issuer {
        self.main_program().issuer()
    }
    /// Returns the library if it is already in the process's link map (`dlopen(RTLD_NOLOAD)`).
    fn in_process(&self, soname: &CStr) -> Option<Library> {
        let _ = (soname,);
        None
    }
    /// Loads the library (`dlopen(soname, flags)`; [`LoadFlags::standard`] is `NOW | LOCAL`).
    ///
    /// ```ignore
    /// // SAFETY: libcuda is built to be loaded at run time; its initialisers are sound on any
    /// // thread, it uses no initial-exec TLS, and its symbols are called at their CUDA types.
    /// let cuda = unsafe { w.loader().open(c"libcuda.so.1", LoadFlags::standard()) }?;
    /// ```
    ///
    /// # Errors
    ///
    /// [`LoadFailure::Absent`] when no file of that name is found, and
    /// [`LoadFailure::NotLoaded`] when one is found and does not load. The default answers
    /// `Absent`: a world that loads nothing finds nothing.
    ///
    /// # Safety
    ///
    /// Loading a library runs code no loader can check: the initialisers (ELF constructors,
    /// `.init_array`) of the library and of every dependency it brings in, at once, on this
    /// thread. The caller ensures that:
    ///
    /// - the file `soname` resolves to is the library the caller means: the dynamic loader picks
    ///   it from what the process's environment and files control (`LD_LIBRARY_PATH`, the
    ///   caller's `RUNPATH`/`RPATH`, `/etc/ld.so.cache`; a `soname` holding a `/` is opened as
    ///   that path, relative to the working directory), so whoever controls those controls the
    ///   code this call runs;
    /// - every initialiser that runs is sound in this process now: the library is built to be
    ///   loaded at run time, and its initialisers break no invariant other code holds (the
    ///   allocator, signal dispositions, the environment while other threads read it);
    /// - its thread-local storage works for the threads that use it (a library with initial-exec
    ///   TLS loaded after start-up may find no room in the static TLS block);
    /// - its termination routines (destructors, `.fini_array`), which run at the process's exit
    ///   since a [`Library`] is never closed, are sound then;
    /// - with [`LoadFlags::GLOBAL`], its symbols may interpose on later lookups in the global
    ///   scope, and each such interposition is sound;
    /// - each symbol later taken from it is used at its real type and under its own contract: the
    ///   address [`symbol`](Self::symbol) returns carries no type.
    ///
    /// A world that serves a library from fakes runs no code for it, but one it routes to the
    /// real linker is loaded as the real linker loads it; the contract is the trait's, for
    /// every world.
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    unsafe fn open(&self, soname: &CStr, flags: LoadFlags) -> Result<Library, LoadFailure> {
        let _ = (flags,);
        Err(LoadFailure::Absent {
            soname: soname.into(),
            reason: std::format!("{}: cannot open shared object file: this world loads no library", soname.to_string_lossy()),
        })
    }
    /// Loads `members` as one set: each resolves its names against all of them, and with
    /// [`LoadFlags::standard`] nothing outside the set sees any of them.
    ///
    /// A set is for libraries that only load together: a vendor's files that use each other's
    /// symbols and do not record the files they need (no `DT_NEEDED` entry), so that
    /// [`open`](Self::open) of any one alone fails with an undefined symbol. The set is loaded as
    /// the dynamic linker loads one library that needs every member, in the order listed.
    ///
    /// The answer is the set's own token. Each member is then in the process:
    /// [`in_process`](Self::in_process) answers its token, and a symbol is looked up through the
    /// member that defines it, or through the set, which finds the first member listed that
    /// defines the name. Four rules are the dynamic linker's, and hold in every world:
    ///
    /// - **One object per soname.** A member already loaded joins as the object it is, and a
    ///   later `open` of a member answers the object the set loaded. Two sets may share a member;
    ///   their other members do not see each other.
    /// - **The scope is mutual.** Every member can find every other member's symbols from then
    ///   on, a member that was loaded before the set among them: its later lookups, and the
    ///   functions it bound lazily and has not called yet, reach the set.
    /// - **The first load wins.** A reference is resolved when its object is first loaded, and
    ///   joining a set does not resolve it again: a member loaded alone earlier keeps what it
    ///   found, and what it found missing.
    /// - **The first member listed that defines a name wins,** for every member, one that defines
    ///   the name itself included; and a member's definition is found before any member's own
    ///   dependency's.
    ///
    /// `flags` are `open`'s. With [`LoadFlags::GLOBAL`] every member and its dependencies enter
    /// the global scope, and the set keeps nothing to itself.
    ///
    /// ```
    /// use worldports::{LoadFailure, LoadFlags, Loader, NoLoader};
    ///
    /// let members = [c"libblock_nvme.so.4", c"libblock_env.so.4", c"libcrypto.so.3"];
    /// // SAFETY: a world with no dynamic linker loads nothing, so no initialiser runs.
    /// let refused = unsafe { NoLoader.open_set(&members, LoadFlags::standard()) }.unwrap_err();
    /// // The failure names a member: here the first, as the world opens no set at all.
    /// assert!(matches!(&refused, LoadFailure::NotLoaded { soname, .. } if soname.as_c_str() == members[0]));
    /// ```
    ///
    /// ```ignore
    /// // SAFETY: the vendor builds these files to be loaded into one program together; their
    /// // initialisers are sound on any thread, and no two of them define one name.
    /// let set = unsafe { w.loader().open_set(&members, LoadFlags::standard()) }?;
    /// let nvme = w.loader().in_process(members[0]).expect("a member of an open set is loaded");
    /// ```
    ///
    /// # Errors
    ///
    /// [`LoadFailure::Absent`] naming the member when a member's file is found nowhere: a caller
    /// with members it can do without opens the set again without that one, since a failed set
    /// leaves nothing loaded. [`LoadFailure::NotLoaded`] naming the first member for any other
    /// failure, with the loader's text: a name no member defines (the list is a file short), a
    /// dependency of a member found nowhere, a failing initialiser, an empty list (the soname is
    /// then empty), or a world that cannot open a set. A world that refuses the call itself names
    /// the first member. The default answers `NotLoaded`: a set cannot be made of single
    /// [`open`](Self::open)s, so a world opens sets only by implementing this method.
    ///
    /// # Safety
    ///
    /// As [`open`](Self::open)'s, for every member and every dependency the set brings in, whose
    /// initialisers all run at once on this thread. The caller also ensures that:
    ///
    /// - the list is the vendor's: the files are built to be loaded into one program together;
    /// - where two members define one name, every member's use of the first one listed is sound,
    ///   as is a member's use of another member's definition in place of its own dependency's;
    /// - a member loaded before the set, which now reaches the other members' symbols in its
    ///   later lookups, is sound with them.
    #[expect(unsafe_code, reason = "a contract: the `# Safety` section states what the caller upholds")]
    unsafe fn open_set(&self, members: &[&CStr], flags: LoadFlags) -> Result<Library, LoadFailure> {
        let _ = (flags,);
        let first = members.first().copied().unwrap_or(c"");
        Err(LoadFailure::NotLoaded {
            soname: first.into(),
            reason: std::format!("{}: this world opens no set of libraries", first.to_string_lossy()),
        })
    }
    /// Returns the main program (`dlopen(NULL)`).
    fn main_program(&self) -> Library;
    /// Returns a symbol of `lib` (`dlsym`); `None` when it is missing. For a thread-local
    /// symbol, the address is the calling thread's instance.
    ///
    /// # Panics
    ///
    /// A world may panic when the token was issued by another world ([`Library::issuer`]). The
    /// default does (coherence rule 8), then answers `None` for its own.
    #[track_caller]
    fn symbol(&self, lib: Library, name: &CStr) -> Option<NonNull<c_void>> {
        refuse_foreign(lib.issuer(), self.issuer(), "symbol");
        let _ = name;
        None
    }
    /// Returns a symbol of `lib` at `version` (`dlvsym`); `None` when it is missing.
    ///
    /// # Panics
    ///
    /// A world may panic when the token was issued by another world ([`Library::issuer`]). The
    /// default does (coherence rule 8), then answers `None` for its own.
    #[track_caller]
    fn versioned_symbol(&self, lib: Library, name: &CStr, version: &CStr) -> Option<NonNull<c_void>> {
        refuse_foreign(lib.issuer(), self.issuer(), "versioned_symbol");
        let _ = (name, version);
        None
    }
    /// Returns a symbol in the process's global scope (`dlsym(RTLD_DEFAULT)`). For a thread-local
    /// symbol, the address is the calling thread's instance.
    fn global_symbol(&self, name: &CStr) -> Option<NonNull<c_void>> {
        let _ = (name,);
        None
    }
    /// Returns a symbol at `version` in the global scope (`dlvsym(RTLD_DEFAULT)`).
    fn global_versioned_symbol(&self, name: &CStr, version: &CStr) -> Option<NonNull<c_void>> {
        let _ = (name, version);
        None
    }
    /// Returns the link-map object of `lib` (`dlinfo(RTLD_DI_LINKMAP)`).
    ///
    /// # Panics
    ///
    /// A world may panic when the token was issued by another world ([`Library::issuer`]).
    fn object_of(&self, lib: Library) -> LoadedObject;
    /// Returns the loaded object one of whose segments holds `addr` (`dl_iterate_phdr`); `None`
    /// outside every object.
    fn object_at(&self, addr: NonNull<c_void>) -> Option<LoadedObject> {
        let _ = (addr,);
        None
    }
    /// Returns whether the symbol `dladdr1(RTLD_DL_SYMENT)` finds at `addr` is undefined
    /// (`SHN_UNDEF`).
    ///
    /// An address names a symbol only while the object holding it stays loaded. The call takes
    /// its own reference on that object for the read, so another thread's `dlclose` cannot
    /// unload the symbol table under it, and gives the reference back (`dlclose`) when the
    /// answer is read; after that, the address may name another object's code.
    fn is_undefined_at(&self, addr: NonNull<c_void>) -> bool;
    /// Returns the path the loader opened `obj` by (the link map's `l_name`, `dladdr`'s
    /// `dli_fname`, as copied when the token was made), often the soname's link; `None` for the
    /// main program's empty name. It answers even after the object is unloaded.
    ///
    /// # Panics
    ///
    /// A world may panic when the token was issued by another world ([`LoadedObject::issuer`]).
    /// The default does (coherence rule 8), then answers `None` for its own.
    #[track_caller]
    fn file_of(&self, obj: LoadedObject) -> Option<PathBuf> {
        refuse_foreign(obj.issuer(), self.issuer(), "file_of");
        None
    }
    /// Returns the file the kernel maps over `addr`, from `/proc/self/maps`: absolute, its links
    /// resolved (`libibverbs.so.1.15.61.0` where `file_of` says `libibverbs.so.1`).
    fn mapped_file_at(&self, addr: NonNull<c_void>) -> Option<PathBuf> {
        let _ = (addr,);
        None
    }
    /// Returns the name of the symbol at `addr` (`dladdr`'s `dli_sname`), copied out.
    ///
    /// As with [`is_undefined_at`](Self::is_undefined_at), the address names the symbol only
    /// while its object stays loaded: the call holds a reference on the object until the name is
    /// copied, then gives it back, so the answer may describe an object unloaded since.
    fn symbol_at(&self, addr: NonNull<c_void>) -> Option<CString> {
        let _ = (addr,);
        None
    }
    /// Returns every object in the link map, in load order, the main program first
    /// (`dl_iterate_phdr`). The default is a world that loads nothing: the main program alone.
    ///
    /// A loader that opens libraries ([`open`](Self::open) answering `Ok`) overrides it to list
    /// each library it opened, after the main program: the default does not, and
    /// [`loader_coherence`](crate::conformance::loader_coherence) refuses an opened library missing
    /// from the link map (rule 5).
    fn link_map(&self) -> Vec<LoadedObject> {
        vec![self.object_of(self.main_program())]
    }
}

/// Panics when a token issued by `token` reaches the loader whose id is `own`: coherence rule 8,
/// for the trait's defaults.
#[track_caller]
fn refuse_foreign(token: Issuer, own: Issuer, call: &str) {
    assert!(
        token == own,
        "Loader::{call} was given a token of another world (issuer {}, this loader's is {})",
        token.get(),
        own.get()
    );
}
