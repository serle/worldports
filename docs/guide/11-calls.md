# Labelled calls, observers and faults: failing the one call a test is about

This chapter teaches how a test makes one particular call of a program fail, or watches it
happen. It covers labelled calls (`sites!` and `w.at(site)`), the observer that a world tells of
each labelled call and each point, and the `Kernel` seam under `Host` seen from the side of a
test that injects faults: `Kernel::enter`, `TypedCall`, `admits_real` and `RawCall`. It builds
the worked example chapter [04](04-files.md) asks for, a durable save whose sync fails with `EIO`
and a service that refuses to report it as saved. It is honest about the calls that seam cannot
reach, and shows the tool for those: a wrapper part, built piece by piece. Chapter [01](01-worlds.md) introduced
worlds, `parts!` and the `Kernel` seam; this one is about using them to fault a call.

-----

## 1. The problem

Take the service from chapter [04](04-files.md): each evening it saves the closing SPX (S&P 500
index) level and then tells the trading desk "saved". The save is three steps, and the first and
third each end in a **sync**, a call whose success means the data survives a power cut
(`fdatasync(2)` for the file's bytes, `fsync(2)` for the directory that holds its name).

```text
   save_close(w, dir, "5912.25")
     1. write spx.close.tmp, then sync_data(tmp)      <- the bytes
     2. rename spx.close.tmp -> spx.close
     3. sync_all(dir)                                  <- the name
   then tell the desk: "saved 5912.25"
```

The test that matters is: *the disk answered `EIO` (an input/output error) on step 1's sync; does
the service refuse to tell the desk "saved"?* A real `fdatasync` almost never fails on a
developer's machine, so that branch never runs before production. Three things stand in the way
of a test that runs it.

- **Which call?** A program makes many syncs: the service's own two, and a log library's, and a
  cache's. "Fail the next `fdatasync`" fails whichever comes first, which may be the log's. The
  test needs to name *this* call, in *this* library.
- **How to reach it?** The fault must arrive under the program's real code paths, so the test
  checks the code that will run in production, not a copy.
- **What happened?** A test also wants to see which labelled calls ran, in what order, and to
  stop or alter the program at a place where it makes no call at all ("after the rename, before
  the directory sync").

Four terms first, used through the chapter.

| Term | Meaning |
|---|---|
| **call** | one method of a part, such as `w.fs().sync_data(&file)` |
| **catalogue entry** | the stable name of a call, `<part>.<method>`: `fs.sync_data`, `os.munmap`. It says *what* is called, not *who* calls it |
| **fault injection** | making a call answer an error the test chose, as if the system had answered it |
| **observer** | a value a world tells of each labelled call and each point as the program reaches it |

-----

## 2. The idea

### 2a. A site names who is calling

A **site** is a name a library gives to one of its own calls: `closes.sync_close` is "the sync
the closes library makes after writing the closing level". Its form is `<library>.<site>`. A
catalogue entry names the call; a site names the place in a library's code. A **labelled call**
is a call made through its site, so the world knows both names.

```text
   library code                         catalogue entry     site
   ---------------------------------    ---------------     ------------------
   log:    sync_data(&segment)          fs.sync_data        (unlabelled)
   closes: sync_data(&tmp)              fs.sync_data        closes.sync_close
   closes: sync_all(&dir)               fs.sync_all         closes.sync_dir
   cache:  sync_data(&index)            fs.sync_data        (unlabelled)

   "fail fs.sync_data"       -> hits whichever of three runs first
   "fail closes.sync_close"  -> hits exactly one
```

Think of a catalogue entry as a job title ("cashier") and a site as a name badge ("Ana, till 3"):
a manager who wants to talk to one person calls her by name, not by title.

A **point** is a site where the library calls nothing: a named place in its code. A test can
count arrivals there, stop the program there, or, for a **payload point**, change the value the
library hands it.

### 2b. A labelled call, step by step

A world has three hooks for labels, all of which do nothing unless the world says otherwise:
`enter_site` (called just before a labelled call), `leave_site` (just after it returns, or
unwinds) and `reach_point`. On `Host` with its default parts they are empty and inlined, so a
labelled call compiles to the plain call.

```text
   w.at(sites::COMMIT).write_at_with(&log, bufs, at, RwFlags::DSYNC)
     |
     |-- w.enter_site("log.commit", "fs.write_at_with")     the observer arms a fault, or records
     |
     |-- w.fs().write_at_with(&log, bufs, at, DSYNC)        the part's own call, unchanged
     |      |
     |      |  (on Host, for a call that goes through the Kernel seam:)
     |      |-- kernel.enter(TypedCall "fs.write_at_with")  may answer Err: the call has no effect
     |      |-- the raw system call, pwritev2(2)
     |      '-- kernel.leave(TypedCall, outcome)
     |
     '-- w.leave_site()                                     the observer disarms
```

The label carries no behaviour of its own. It tells the world "the next call is this site's";
what happens then is up to the observer and the part. That split is the whole design: a library
labels its calls once, and each test decides what a label means to it.

### 2c. Who can make which call fail

There are two places a fault can come from, and they reach different calls.

```text
                      the call to fail
                            |
         does it go through Kernel::enter on Host?
         (RAW_CALLS has a row for its catalogue entry)
              |                                  |
             yes                                 no
   (positional I/O, statx, the syncs,   (the whole-file and path calls,
    set_len, renameat2, most Os calls)   locks, extended attributes)
              |                                  |
   a Kernel: enter answers the        the kernel can only refuse the real call
   chosen errno (EIO, ENOMEM),        through admits_real(RawCall::StdFile):
   scoped to a site by the            an `Unsupported` error, never EIO
   kernel's own observer                         |
              |                       for a chosen errno: replace the part
              v                       (parts! { fs: .. }) with a wrapper over
   Host::with_kernel(k)               StdFs that answers it, scoped to a site
                                      by the wrapper's own observer
```

-----

## 3. How worldports does it

### 3a. `sites!`: a library's table of sites

[`sites!`](https://docs.rs/worldports/0.3.0/worldports/macro.sites.html) (feature `macros`, on by
default) declares a library's sites, one row each:

```text
   worldports::sites! {
       closes.sync_close: fs.sync_data,      <library>.<site>: <part>.<call>
       closes.saved:      point,             a point
       feed.before_send:  point(QuoteBatch), a payload point: the hook may change the batch
   }
```

It writes a module `sites` holding one constant per row, named by the site's last segment in
capitals (`sites::SYNC_CLOSE`), and `sites::TABLE`, a
[`Sites`](https://docs.rs/worldports/0.3.0/worldports/struct.Sites.html) whose `rows()` are each
site and its call's entry (`("closes.sync_close", "fs.sync_data")`). Each constant is a
[`Site<C>`](https://docs.rs/worldports/0.3.0/worldports/struct.Site.html), typed by the call it
labels. The call is a [`Call`](https://docs.rs/worldports/0.3.0/worldports/trait.Call.html), a
type standing for one method, whose one constant is its catalogue entry.

`Call` is open. A library implements it for calls of its own, such as each entry of a C library
it binds (`verbs.ibv_post_send`), so a test world can count and fault them by the same entry name.
Such an entry is `<library>.<entry>`; the prefixes `clock`, `fs`, `env`, `os`, `net`, `shm`,
`loader`, `random`, `threads`, `processes`, `signals` and `trap` are the contract's own.
`w.at(site)` labels only the contract's calls: a `Site` of another library's call has no method.

The macro checks each row where it is written, so a mistake is a compile error at the token that
breaks the rule:

- the part must be one of `fs`, `shm`, `env`, `os` and `loader`, and the call one of its methods
  (an unknown call lists the valid ones: ``error: `fsync` is not a call of fs; its calls: open,
  read, …``). Only these five parts have labelled calls in 0.3.0; the clock, random, network,
  threads, processes and signals parts have none;
- the library's name is never a part's name (`fs.save` is refused), so a name always says
  whether it is a part's call or a library's site;
- two sites ending in the same segment are refused, because they would name one constant.

*What goes wrong without the check:* a site name is data a test also writes ("fault
`closes.sync_close`"). A typo on either side would make a fault that never fires, and a test that
passes for the wrong reason.

**The cost is nothing in a release build.** The constants are names. A binary carries the table
itself only when worldports' feature `site_tables` is on; then
[`Sites::linked()`](https://docs.rs/worldports/0.3.0/worldports/struct.Sites.html#method.linked)
returns every table linked into it, which a simulator uses to check that a fault it is given names
a real site. A simulator turns the feature on in its own test build; a program's release build
never should, and the repository's `release-scan` lane checks the release binary holds no table.

### 3b. `w.at(site)`: making the labelled call

[`World::at`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html#method.at) returns an
[`At`](https://docs.rs/worldports/0.3.0/worldports/struct.At.html), the world seen through one
site. It has exactly one method: the call the site was declared for, with the part's own
signature. `w.at(sites::SYNC_CLOSE).sync_data(&tmp)` is `w.fs().sync_data(&tmp)`, labelled.

Because the site is typed by its call, a site cannot label a different call. Using the
`sync_all` site `quotes.save` for a lock fails to compile (from the repository's compile-fail
tests):

```text
error[E0599]: no method named `flock` found for struct `worldports::At<'_, W, worldports::fs_calls::SyncAll>` in the current scope
 --> ui/sites_view_of_another_call.rs:8:31
  |
8 |     let _ = w.at(sites::SAVE).flock(file, worldports::FlockOp::EXCLUSIVE);
  |                               ^^^^^ method not found in `worldports::At<'_, W, worldports::fs_calls::SyncAll>`
```

*What goes wrong without the type:* a site declared for `sync_all` but used for a `flock` would
make the table lie, and a fault declared on "the site's `sync_all`" would fire at a lock.

A point is reached the same way: `w.at(sites::SAVED).reach()` for a bare point,
`w.at(sites::BEFORE_SEND).reach_with(&mut batch)` for a payload point. A point never fails: it is
no call. A part's `unsafe fn` gets an `unsafe` view, which passes the caller's obligation through
unchanged.

### 3c. The hooks, and who hears them

[`World::enter_site`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html#method.enter_site),
[`leave_site`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html#method.leave_site)
and [`reach_point`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html#method.reach_point)
are provided methods of `World` whose default does nothing. Each is `#[track_caller]`, so
`std::panic::Location::caller()` inside an override names the program's line, not worldports'.
`leave_site` runs from a guard's drop, so it runs even when the call panics.

A world written by hand overrides them. The two worlds of `worldports-host` forward them to a
[`SiteObserver`](https://docs.rs/worldports-host/0.3.0/worldports_host/trait.SiteObserver.html), a
trait with the same three methods, each defaulting to nothing:

```text
   parts! { .., sites: obs }        --->  obs.enter_site / leave_site / reach_point
   (default `sites: ()`, which observes nothing)

   Host::with_kernel(k)             --->  k.enter_site / leave_site / reach_point
   (every Kernel is a SiteObserver; Linux's methods do nothing)
```

**Why every `Kernel` is a `SiteObserver`.** The `enter_site` hook returns nothing: it cannot make
a call fail. A fault needs two halves, one that knows *where* the program is (the observer) and
one that can answer an error (the kernel's `enter`, or a part's method). Making the kernel its
own observer puts both halves in one value with shared state, so a site's fault reaches the
kernel once and at the right call. A world composed with `parts!` and a kernel-backed part names
the same kernel twice: `os: LibcOs::with_kernel(clock, k.clone()), sites: k`, where
`LibcOs::with_kernel` builds `Host`'s system-calls part over the clock its deadlines are read on
and the kernel `k`.

### 3d. The `Kernel` seam, from a fault's point of view

[`Kernel`](https://docs.rs/worldports-host/0.3.0/worldports_host/trait.Kernel.html) is the trait
of system calls under `Host`'s parts (chapter [01](01-worlds.md), section 3e). Four items matter to a
fault.

- **The typed call.** A **typed call** is one method of a part as `Host` implements it
  (`LibcOs::munmap`, `StdFs::write_at`); a **raw call** is one system call underneath
  (`munmap(2)`, `pwrite(2)`). A typed call may make several raw calls.
  [`TypedCall`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.TypedCall.html) is
  what the kernel is told: `entry()` is its catalogue entry, and its `Display` writes the
  arguments (`12 bytes at 0`), formatted only if the kernel asks.
- **[`enter`](https://docs.rs/worldports-host/0.3.0/worldports_host/trait.Kernel.html#method.enter)**
  is called before the typed call's first raw call. An `Err` *is* the typed call's answer, and the
  call has no effect: no raw call is made. A refused `munmap` gives the mapping back through its
  `HandBackError`. This is where a fault-injecting kernel answers `EIO`.
- **[`leave`](https://docs.rs/worldports-host/0.3.0/worldports_host/trait.Kernel.html#method.leave)**
  is called after the last raw call, with the outcome; not at all when `enter` refused.
- **[`admits_real`](https://docs.rs/worldports-host/0.3.0/worldports_host/trait.Kernel.html#tymethod.admits_real)**
  answers whether one raw call, named by a
  [`RawCall`](https://docs.rs/worldports-host/0.3.0/worldports_host/enum.RawCall.html), may run for
  real. It is a yes or no: a "no" makes the call answer `ErrorKind::Unsupported` carrying a
  [`RefusedCall`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.RefusedCall.html)
  that names the raw call. `RawCall::StdFile` stands for every `std::fs` call `StdFs` makes.

A fault-injecting kernel is then an observer and a kernel sharing one flag:

```text
   enter_site("log.commit", ..)      inside := (site == the one to fault)
   enter(TypedCall)                  if inside: answer Err(EIO), no effect
                                     else: Ok, and the real call runs
   leave_site()                      inside := false
```

Its `unsafe impl` is sound by the rule chapter [01](01-worlds.md) gives: a kernel that forwards
to the real call, or refuses with an `Err` *instead of* making it, keeps every promise, because a
refusal has no effect to trust.

### 3e. The honest limit: calls that skip `enter`

Not every call on `Host` passes through `Kernel::enter`. For the files part, `StdFs`:

| Calls | Through `enter`? | What a kernel can do |
|---|---|---|
| storage calls: `read_at`, `write_at`, their `_with` forms, `statx`, `fstat`, `fstatfs`, `fallocate`, `set_len`, `rename_at`, `set_times`, `sync_file_range`, `sync_all`, `sync_data`, the `ioctl` reads | yes | answer any error from `enter` |
| locks, extended attributes, `open_by_handle_at` | no: `admits_real(StdFile)`, then the raw call directly | refuse, as `Unsupported` |
| whole-file and path calls (`read`, `read_to_string`, `write`, `open_dir`, `open_at`, `unlink_at`, …) | no: `admits_real(StdFile)`, then `std::fs` | refuse, as `Unsupported` |

Chapter [18](18-codebase.md), section 3d, lists the same boundary for every part: the waits, `futex_wake`,
the once-per-process facts, the fork guard and the workers skip `enter` too, and each wait asks
`admits_real` first. A program can ask the question itself:
[`RAW_CALLS`](https://docs.rs/worldports-host/0.3.0/worldports_host/constant.RAW_CALLS.html) has
one row per catalogue entry that reaches a kernel, so an entry with no row skips `enter`.

So on `Host` a kernel can make a sync answer `EIO`: `fs.sync_data` and `fs.sync_all` have rows,
and section 4a does exactly that. For a call with no row, such as the whole-file
`read_to_string`, the nearest a kernel comes is a refusal through `admits_real(RawCall::StdFile)`,
scoped to a site, which fails the call with `Unsupported`. That does run the caller's error
branch, but it is not the disk's answer, and code that treats `Unsupported` specially (a fallback
for a filesystem without a feature) takes the wrong branch.

### 3f. For the calls a kernel cannot reach: a wrapper part

To choose the errno of a call that skips `enter`, replace the part, not the kernel. A **wrapper
part** is a part of the test's own that forwards each call to `Host`'s part, `StdFs`, and answers
the fault itself where the test asks. It goes into a world with `parts! { fs: .. }`, and it is
also the world's observer (`sites: ..`), so it knows which site the program is in.

```text
   parts! { fs: wrapper.clone(), sites: wrapper }
     w.at(sites::LOAD).read_to_string(&path)
        |-- enter_site  -> wrapper arms           (it is the observer)
        |-- wrapper.read_to_string(&path)
        |      armed? -> Err(EIO), nothing read
        |      else   -> StdFs.read_to_string: the real read
        '-- leave_site  -> wrapper disarms
     every other call: wrapper -> StdFs, the real one
```

Reach for a kernel first: it keeps all of `Host`'s own code under the fault, and it is a dozen
lines. A wrapper is for the calls in the last two rows of the table above, and it costs more
plumbing, which section 3g takes apart.

### 3g. Anatomy of a wrapper part

A world is not a bag of independent parts. A file the files part opened can be mapped by the
system-calls part (`os().mmap_file(&file, ..)`); a memfd the system-calls part made can be sized
by the files part. So `World` states, as bounds on its associated types, which part's resources
each other part must accept. For the files part the bound reads:

```text
   type Fs: Fs<File: AsDescriptor<Self::Os> + AsDescriptor<Self::Net> + AsDescriptor<Self::Processes>,
               Dir:  AsDescriptor<Self::Os>>
            + Scheduled<Self::Threads>;
```

A wrapper files part therefore has to answer four questions, and each is one trait.

**1. What does my part read from a resource named in a call?**
[`Descriptors`](https://docs.rs/worldports/0.3.0/worldports/trait.Descriptors.html) is the trait
every part implements to say so, through its generic associated type `Descriptor<'a>`. A part
over the kernel reads a borrowed file descriptor; an in-memory part might read an index into a
table of its own. The wrapper reads `Option<BorrowedFd<'a>>`: `Some(fd)` for one of its own
resources, `None` for anyone else's. `None` is `Option`'s `Default`, which matters in step 3. Its
one method, `library_descriptor`, says what the part reads from a
[`LibraryFd`](https://docs.rs/worldports/0.3.0/worldports/struct.LibraryFd.html), a descriptor a
C library handed out (chapter [08](08-heterogeneous.md)); the wrapper reads its number, as
`Host`'s parts do.

**2. Which resources can my part name?**
[`AsDescriptor<P>`](https://docs.rs/worldports/0.3.0/worldports/trait.AsDescriptor.html) is "a
resource part `P` can name in a call", with one method, `as_descriptor`, returning `P`'s
`Descriptor`. The `Fs` trait requires `File: AsDescriptor<Self>` and `Dir: AsDescriptor<Self>`:
a part can always name its own resources. The wrapper's files are a newtype over
`std::fs::File` (`WrappedFile`), not `std::fs::File` itself, because `Host`'s parts already treat
`std::fs::File` as *their* file; the wrapper's files must be a type the world can tell apart.

**3. How do my resources look to the other parts, and theirs to mine?** This is the cross
product the `World` bound asks for: every wrapper resource named to every `Host` part, and every
`Host` resource named to the wrapper.
[`foreign_part!`](https://docs.rs/worldports-host/0.3.0/worldports_host/macro.foreign_part.html)
writes all of it from one line. For one resource, `foreign_part! { part: LoadFails, resources:
[WrappedFile, WrappedDir] }` expands to impls of this shape:

```text
   // the wrapper's file, named to each of Host's parts: a foreign descriptor
   impl<C: Clock, K: Kernel> AsDescriptor<LibcOs<C, K>> for WrappedFile {
       fn as_descriptor(&self) -> HostDescriptor<'_> { HostDescriptor::FOREIGN }   // EBADF
   }
   ... the same for StdFs, LibcNet, LibcProcesses, LibcSignals and PosixShm

   // each of Host's resources, named to the wrapper: "none of mine"
   impl AsDescriptor<LoadFails> for std::fs::File {
       fn as_descriptor(&self) -> Option<BorrowedFd<'_>> { Default::default() }   // None
   }
   ... the same for StdDir, LibcFd, every socket, pipe, child, pidfd, region and subscription
```

*What goes wrong without it:* `parts! { fs: wrapper }` fails to compile with a missing
`AsDescriptor` bound, and writing the dozens of impls by hand is where a test author gives up.
The macro names the part and resources as types with no parameters of their own; a generic part
writes the impls by hand.

**4. Which threads may my part sit beside?**
[`Scheduled<T>`](https://docs.rs/worldports/0.3.0/worldports/trait.Scheduled.html) marks a part
as fit to sit in one world beside the `Threads` part `T`; `World` requires it of every part. A
simulated world (chapter [15](15-simulation.md)) runs one thread at a time, so a thread that
blocks inside a real system call would stop every other thread with it. The wrapper's calls are
real reads and syncs, so it is `Scheduled` only by `Host`'s threads, `LibcThreads`, and a world
that put it beside a simulated `Threads` would not compile. A stand-in part that never waits is
`Scheduled` by every `Threads`. `foreign_part!` writes no `Scheduled` impl, so the part states
its own beside the macro: `impl<C: Clock, K: Kernel> Scheduled<LibcThreads<C, K>> for LoadFails
{}` for the wrapper, and `impl<T: Threads> Scheduled<T> for P {}` for a part that never waits.

The last requirement is not a question but a marker: `Fs::File` and `Fs::Dir` must implement
[`Leak`](https://docs.rs/worldports/0.3.0/worldports/trait.Leak.html), the trait behind
`resource.leak()` (keep this resource open for the rest of the process, on purpose). Its default
forgets the resource; a world that counts open resources overrides it. A wrapper takes the
default with an empty `impl Leak for WrappedFile {}`.

```text
                          WrappedFile / WrappedDir           std::fs::File, StdDir, LibcFd, ...
                          (the wrapper's resources)          (Host's resources)
                          ---------------------------        ----------------------------------
   named to the wrapper   your AsDescriptor impl: Some(fd)   foreign_part!: None ("not mine")
   named to Host's parts  foreign_part!: FOREIGN (EBADF)     Host's own impls
```

-----

## 4. Worked examples

### 4a. The save whose sync fails with `EIO`

The service from section 1, generic over the world, with its two syncs labelled. The test faults
each sync in turn through a kernel and checks what the desk is told; the same code then runs on
plain `Host`.

```rust
use std::{
    io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use worldports::{OpenOptions, Reach, RenameFlags, prelude::*};
use worldports_host::{Host, Kernel, RawCall, SiteObserver, TypedCall};

worldports::sites! {
    closes.sync_close: fs.sync_data,
    closes.sync_dir: fs.sync_all,
}

/// Saves the closing level durably: the bytes, the name, then the directory.
fn save_close<W: World>(w: &W, dir: &Path, level: &str) -> io::Result<()> {
    let fs = w.fs();
    let d = fs.open_dir(dir)?;
    let tmp = fs.open_at(&d, "spx.close.tmp", OpenOptions::new().write(true).create(true).truncate(true))?;
    fs.write_at(&tmp, level.as_bytes(), 0)?;
    w.at(sites::SYNC_CLOSE).sync_data(&tmp)?;
    fs.rename_at(&d, "spx.close.tmp", &d, "spx.close", RenameFlags::empty())?;
    w.at(sites::SYNC_DIR).sync_all(&d)
}

/// What the desk is told: "saved" only when every step succeeded.
fn report<W: World>(w: &W, dir: &Path, level: &str) -> String {
    match save_close(w, dir, level) {
        Ok(()) => format!("saved {level}"),
        Err(e) => format!("NOT saved: {e}"),
    }
}

/// A kernel that answers `EIO` to the typed call made inside the site `fault_at`; every other
/// call is the real one.
#[derive(Clone)]
struct SyncFails {
    fault_at: &'static str,
    armed: Arc<AtomicBool>,
}

impl SyncFails {
    fn at(site: &'static str) -> Self {
        Self { fault_at: site, armed: Arc::default() }
    }
}

impl SiteObserver for SyncFails {
    fn enter_site(&self, site: &'static str, _call: &'static str) {
        self.armed.store(site == self.fault_at, Ordering::Relaxed);
    }
    fn leave_site(&self) {
        self.armed.store(false, Ordering::Relaxed);
    }
}

// SAFETY: every call is the real one; `enter` only refuses, before any effect.
unsafe impl Kernel for SyncFails {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn enter(&self, _call: &TypedCall<'_>) -> io::Result<()> {
        if self.armed.load(Ordering::Relaxed) {
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        Ok(())
    }
}

fn main() -> io::Result<()> {
    let dir = std::env::temp_dir().join(format!("guide-calls-save-{}", std::process::id()));
    Host.fs().create_dir_all(&dir)?;
    let close = dir.join("spx.close");

    // 1. The file's sync fails: nothing was renamed, and the desk is not told "saved".
    let w = Host::with_kernel(SyncFails::at("closes.sync_close"));
    assert_eq!(report(&w, &dir, "5912.25"), "NOT saved: Input/output error (os error 5)");
    assert_eq!(Host.fs().read(&close).unwrap_err().kind(), io::ErrorKind::NotFound);

    // 2. The directory's sync fails: the name is in place but not durable, so still not "saved".
    let w = Host::with_kernel(SyncFails::at("closes.sync_dir"));
    assert_eq!(report(&w, &dir, "5912.25"), "NOT saved: Input/output error (os error 5)");
    assert_eq!(Host.fs().read_to_string(&close)?, "5912.25");

    // 3. The same code on the real machine.
    assert_eq!(report(&Host, &dir, "5913.00"), "saved 5913.00");
    assert_eq!(Host.fs().read_to_string(&close)?, "5913.00");

    Host.fs().remove_file(&close)?;
    Host.fs().remove_dir(&dir)
}
```

Notice four things. The service never learns it is under test: `save_close` and `report` are the
production code, and on `Host` the labels compile to the plain calls. The site, not the catalogue
entry, chose the sync: case 1 faults the `fs.sync_data` and case 2 the `fs.sync_all`, and an
unlabelled sync elsewhere would pass untouched. Case 2 finds a subtle state, a file that is in
place but whose name is not durable, which only a fault at exactly that step reaches. And every
call of `Host`'s files part ran its own code under the fault: the kernel answered only at the
`enter` of the one labelled sync.

### 4b. A call no kernel reaches: the load whose read fails with `EIO`

At start-up the service reads the last saved close. A missing file means "no close yet"; any
other error must stop the start, never be taken as "no close". The read is the whole-file
`read_to_string`, which has no row in `RAW_CALLS`, so the test replaces the files part with the
wrapper of sections 3f and 3g.

```rust
use std::{
    io,
    os::fd::{AsFd, BorrowedFd},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use worldports::{AsDescriptor, Clock, Descriptors, Leak, LibraryFd, Reach, Scheduled, prelude::*};
use worldports_host::{Host, Kernel, LibcThreads, SiteObserver, StdDir, StdFs, foreign_part, parts};

worldports::sites! {
    closes.load: fs.read_to_string,
}

/// The last saved level, or `None` when none was ever saved. A disk error is an error.
fn last_close<W: World>(w: &W, path: &Path) -> io::Result<Option<String>> {
    match w.at(sites::LOAD).read_to_string(path) {
        Ok(level) => Ok(Some(level)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// `Host`'s files, except that a read inside `closes.load` answers `EIO`.
#[derive(Clone, Default)]
struct LoadFails {
    armed: Arc<AtomicBool>,
}

// Step 2: its own resources, newtypes the world can tell from `Host`'s.
struct WrappedFile(std::fs::File);
struct WrappedDir(StdDir);
// The marker `Fs` asks of a file and a directory: `.leak()` forgets, the default.
impl Leak for WrappedFile {}
impl Leak for WrappedDir {}

// Step 1: what it reads from a resource: a borrowed descriptor of its own, or `None`.
impl Descriptors for LoadFails {
    type Descriptor<'a> = Option<BorrowedFd<'a>>;
    fn library_descriptor<'a>(fd: &'a LibraryFd<'_>) -> Option<BorrowedFd<'a>> {
        Some(fd.as_fd())
    }
}
impl AsDescriptor<LoadFails> for WrappedFile {
    fn as_descriptor(&self) -> Option<BorrowedFd<'_>> {
        Some(self.0.as_fd())
    }
}
impl AsDescriptor<LoadFails> for WrappedDir {
    fn as_descriptor(&self) -> Option<BorrowedFd<'_>> {
        Some(self.0.as_fd())
    }
}
// Step 3: how `Host`'s other parts see these resources, and how this part sees theirs.
foreign_part! { part: LoadFails, resources: [WrappedFile, WrappedDir] }
// Step 4: its calls block in the kernel, as `StdFs`'s do: it sits beside `Host`'s threads only.
impl<C: Clock, K: Kernel> Scheduled<LibcThreads<C, K>> for LoadFails {}

impl SiteObserver for LoadFails {
    fn enter_site(&self, site: &'static str, _call: &'static str) {
        self.armed.store(site == "closes.load", Ordering::Relaxed);
    }
    fn leave_site(&self) {
        self.armed.store(false, Ordering::Relaxed);
    }
}

impl Fs for LoadFails {
    type File = WrappedFile;
    type Dir = WrappedDir;
    fn reach(&self) -> Reach {
        Reach::REAL // every call that is made is the real one
    }
    fn read_to_string(&self, path: impl AsRef<Path>) -> io::Result<String> {
        if self.armed.load(Ordering::Relaxed) {
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        StdFs.read_to_string(path)
    }
}

fn main() -> io::Result<()> {
    let path = std::env::temp_dir().join(format!("guide-calls-load-{}", std::process::id()));

    // Nothing saved yet: "no close", on the real machine.
    assert_eq!(last_close(&Host, &path)?, None);

    // The disk fails the read: an error, not "no close".
    let fs = LoadFails::default();
    let w = parts! { fs: fs.clone(), sites: fs };
    assert_eq!(last_close(&w, &path).unwrap_err().raw_os_error(), Some(libc::EIO));

    // A saved close is read back.
    Host.fs().write(&path, "5912.25")?;
    assert_eq!(last_close(&Host, &path)?.as_deref(), Some("5912.25"));
    Host.fs().remove_file(&path)
}
```

Notice that the wrapper implements only the one call the service makes; any other call on it
answers `Unsupported`, the `Fs` trait's default, so a test learns at once if the code under test
grew a call the wrapper does not forward. And notice the price against 4a: a kernel is a dozen
lines and keeps all of `Host`'s code under the fault, while a wrapper needs its own resource
types and the four traits of section 3g. Use a wrapper only where `RAW_CALLS` has no row.

-----

## 5. Usage

**Recording what a library did, with an observer.** A `parts!` world whose `sites` slot journals
each labelled call and point; every other part is `Host`'s.

```rust
use std::{any::Any, io, sync::{Arc, Mutex}};

use worldports::prelude::*;
use worldports_host::{Host, SiteObserver, parts};

worldports::sites! {
    feed.save_last: fs.write,
    feed.published: point,
}

/// Saves the last SPX level, then marks the place where it counts as published.
fn publish<W: World>(w: &W, path: &std::path::Path, level: f64) -> io::Result<()> {
    w.at(sites::SAVE_LAST).write(path, level.to_string())?;
    w.at(sites::PUBLISHED).reach();
    Ok(())
}

#[derive(Clone, Default)]
struct Journal(Arc<Mutex<Vec<String>>>);

impl SiteObserver for Journal {
    fn enter_site(&self, site: &'static str, call: &'static str) {
        self.0.lock().expect("never poisoned").push(format!("enter {site} {call}"));
    }
    fn leave_site(&self) {
        self.0.lock().expect("never poisoned").push("leave".to_owned());
    }
    fn reach_point(&self, point: &'static str, _: Option<&mut dyn Any>) {
        self.0.lock().expect("never poisoned").push(format!("reach {point}"));
    }
}

fn main() -> io::Result<()> {
    let path = std::env::temp_dir().join(format!("guide-calls-journal-{}", std::process::id()));
    let journal = Journal::default();
    publish(&parts! { sites: journal.clone() }, &path, 5912.25)?;
    assert_eq!(*journal.0.lock().expect("never poisoned"), ["enter feed.save_last fs.write", "leave", "reach feed.published"]);
    publish(&Host, &path, 5912.5)?; // on Host the hooks do nothing
    Host.fs().remove_file(&path)
}
```

Notice that the journal sees the site and the catalogue entry together, and that the point
appears in order with the calls, though it made none.

**Faulting a call that goes through the kernel, at one site.** A kernel that is its own observer
answers `EIO` to the one typed call made inside `log.commit`: here a `DSYNC` write, which is a
durability point (chapter [04](04-files.md), section 3d) that does pass through `Kernel::enter`.

```rust
use std::{io::{self, IoSlice}, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}};

use worldports::{FileOf, OpenOptions, Reach, RwFlags, prelude::*};
use worldports_host::{Host, Kernel, RawCall, SiteObserver, TypedCall};

worldports::sites! {
    log.commit: fs.write_at_with,
}

/// Fails the typed call inside `log.commit` with EIO, and records what it failed.
#[derive(Clone, Default)]
struct CommitFails {
    inside: Arc<AtomicBool>,
    failed: Arc<Mutex<Vec<String>>>,
}

impl SiteObserver for CommitFails {
    fn enter_site(&self, site: &'static str, _: &'static str) {
        self.inside.store(site == "log.commit", Ordering::Relaxed);
    }
    fn leave_site(&self) {
        self.inside.store(false, Ordering::Relaxed);
    }
}
// SAFETY: every call is the real one; `enter` only refuses, before any effect.
unsafe impl Kernel for CommitFails {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, _: RawCall) -> bool {
        true
    }
    fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
        if self.inside.load(Ordering::Relaxed) {
            self.failed.lock().expect("never poisoned").push(format!("{call:?}"));
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        Ok(())
    }
}

/// Appends a record, then commits it with a durable marker.
fn append<W: World>(w: &W, log: &FileOf<W>, record: &[u8]) -> io::Result<()> {
    w.fs().write_at(log, record, 0)?;
    w.at(sites::COMMIT).write_at_with(log, &[IoSlice::new(b"C")], record.len() as u64, RwFlags::DSYNC)?;
    Ok(())
}

fn main() -> io::Result<()> {
    let k = CommitFails::default();
    let w = Host::with_kernel(k.clone());
    let path = std::env::temp_dir().join(format!("guide-calls-commit-{}", std::process::id()));
    let log = w.fs().open(&path, OpenOptions::new().read(true).write(true).create(true))?;

    let e = append(&w, &log, b"SPX 5912.25\n").unwrap_err();
    assert_eq!(e.raw_os_error(), Some(libc::EIO));
    assert_eq!(*k.failed.lock().expect("never poisoned"), ["fs.write_at_with 1 buffers at 12, RwFlags(DSYNC)"]);
    assert_eq!(w.fs().read(&path)?, b"SPX 5912.25\n"); // the record was written; the marker never was

    w.fs().remove_file(&path)
}
```

Notice that the unlabelled `write_at` also passed through `enter` and was let through: the site,
not the entry, picked the call. And `Host::with_kernel` needs no `sites:` slot, because `Host`
tells its kernel of every site.

**Asking which calls a kernel can fault, and what it can do to the rest.** `RAW_CALLS` answers
the first question; for a call it has no row for, the kernel's only lever is `admits_real`.

```rust
use std::{io, sync::{Arc, atomic::{AtomicBool, Ordering}}};

use worldports::{Reach, prelude::*};
use worldports_host::{Host, Kernel, RAW_CALLS, RawCall, RefusedCall, SiteObserver};

worldports::sites! {
    closes.load: fs.read_to_string,
}

fn through_enter(entry: &str) -> bool {
    RAW_CALLS.iter().any(|row| row.entry == entry)
}

/// Refuses every `std::fs` call made inside `closes.load`.
#[derive(Clone, Default)]
struct NoLoadHere(Arc<AtomicBool>);

impl SiteObserver for NoLoadHere {
    fn enter_site(&self, site: &'static str, _: &'static str) {
        self.0.store(site == "closes.load", Ordering::Relaxed);
    }
    fn leave_site(&self) {
        self.0.store(false, Ordering::Relaxed);
    }
}
// SAFETY: every admitted call is the real one; a refused one is never made.
unsafe impl Kernel for NoLoadHere {
    const REACH: Reach = Reach::REAL;
    fn admits_real(&self, call: RawCall) -> bool {
        !(call == RawCall::StdFile && self.0.load(Ordering::Relaxed))
    }
}

fn main() -> io::Result<()> {
    assert!(through_enter("fs.sync_data") && through_enter("fs.sync_all") && through_enter("fs.set_len"));
    assert!(!through_enter("fs.read_to_string") && !through_enter("fs.write"));

    let w = Host::with_kernel(NoLoadHere::default());
    let path = std::env::temp_dir().join(format!("guide-calls-refuse-{}", std::process::id()));
    w.fs().write(&path, "5912.25")?; // outside the site: made
    let e = w.at(sites::LOAD).read_to_string(&path).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::Unsupported); // a refusal, not the disk's EIO
    let refused = e.get_ref().and_then(|e| e.downcast_ref::<RefusedCall>()).map(|r| r.0);
    assert_eq!(refused, Some(RawCall::StdFile));
    assert_eq!(e.to_string(), "the kernel does not admit the real `std_file`");
    assert_eq!(w.fs().read_to_string(&path)?, "5912.25"); // the same call, unlabelled, is made
    w.fs().remove_file(&path)
}
```

Notice the limit in the error itself: `Unsupported`, naming `std_file`. This is the most a
kernel can do to a whole-file call on `Host`; for `EIO`, use the wrapper part of section 4b.

**Changing a library's data at a payload point.** A point with a payload hands the observer a
`&mut dyn Any`; the test downcasts it and drives the library into a state its feed rarely
produces.

```rust
use std::any::Any;

use worldports::prelude::*;
use worldports_host::{Host, SiteObserver, parts};

worldports::sites! {
    feed.before_send: point(Vec<f64>),
}

/// The last SPX quote of the batch, or `None` for an empty batch.
fn last_quote<W: World>(w: &W, mut batch: Vec<f64>) -> Option<f64> {
    w.at(sites::BEFORE_SEND).reach_with(&mut batch);
    batch.last().copied()
}

/// Empties every batch at `feed.before_send`.
#[derive(Clone)]
struct EmptyBatch;

impl SiteObserver for EmptyBatch {
    fn reach_point(&self, point: &'static str, payload: Option<&mut dyn Any>) {
        if point == "feed.before_send" && let Some(batch) = payload.and_then(|p| p.downcast_mut::<Vec<f64>>()) {
            batch.clear();
        }
    }
}

fn main() {
    assert_eq!(last_quote(&Host, vec![5912.25, 5912.5]), Some(5912.5));
    assert_eq!(last_quote(&parts! { sites: EmptyBatch }, vec![5912.25, 5912.5]), None);
}
```

Notice that the payload's type is written in the table, `point(Vec<f64>)`, so `reach_with` accepts
only a `Vec<f64>`; the observer still checks the type with `downcast_mut`, because it hears every
point of every library.

-----

## 6. Guarantees and limits

**worldports promises:**

- A labelled call is the part's own call: `w.at(site).call(..)` calls `w.<part>().call(..)` with
  the same arguments, between `enter_site` and `leave_site`. On `Host` and on a `parts!` world
  with `sites: ()`, the hooks are empty and inlined, and the view compiles to the call.
- A site labels only the call it was declared for (a compile error otherwise), and `sites!`
  refuses an unknown part or call, a library named as a part, and two sites with one constant.
- `leave_site` runs after the call returns or unwinds.
- A release build without `site_tables` carries no site table and no site name.
- On `Host`, an `Err` from `Kernel::enter` is the typed call's answer and no raw call is made; a
  refusal through `admits_real` answers `Unsupported` carrying `RefusedCall`.
- `Host::with_kernel(k)` tells `k` of every site and point; a `parts!` world tells its `sites`
  slot.

**It does not promise:**

- That every call can be faulted by a kernel. The locks, extended attributes,
  `open_by_handle_at`, the whole-file and path calls, the waits and the once-per-process facts
  skip `Kernel::enter`. `RAW_CALLS` says which reach it.
- A chosen errno for a call that skips `enter`. A kernel can only refuse it, as `Unsupported`;
  for `EIO` replace the part (sections 3f, 3g and 4b).
- That an observer's state is per thread. `enter_site` and `leave_site` are called on the calling
  thread, but a flag shared behind an `Arc` is seen by every thread: a call another thread makes
  while the site is open is faulted too. A test with several threads keys the flag by thread
  (`std::thread::current().id()`) or runs the faulted code on one thread.
- Labels on every part. Only `fs`, `shm`, `env`, `os` and `loader` calls can be labelled in 0.3.0.
- That a label means anything to a world that ignores it: a world of your own that does not
  override the hooks makes labelled calls as plain calls.

-----

## 7. Checklist

- Is each call whose failure your tests must cover labelled with a site, named
  `<library>.<site>` after the library that makes it?
- Is each place a test may need to stop or alter the program, with no call there, a `point` or
  `point(T)`?
- To fault a call, did you check `RAW_CALLS` for its catalogue entry first? A row means a kernel
  can answer any errno; no row means a wrapper part.
- Does your faulting kernel or wrapper arm in `enter_site` and disarm in `leave_site`, so it fires
  at the labelled call and nowhere else?
- In a `parts!` world with a kernel-backed part, is the same kernel also the `sites` observer?
- Does the faulting code answer its error *before* any effect, never after it?
- Does the code under test handle `Unsupported` and real I/O errors as different answers?

-----

## 8. Further reading

- docs.rs, the contract:
  [`sites!`](https://docs.rs/worldports/0.3.0/worldports/macro.sites.html),
  [`Site`](https://docs.rs/worldports/0.3.0/worldports/struct.Site.html),
  [`At`](https://docs.rs/worldports/0.3.0/worldports/struct.At.html),
  [`Point`](https://docs.rs/worldports/0.3.0/worldports/struct.Point.html),
  [`Sites`](https://docs.rs/worldports/0.3.0/worldports/struct.Sites.html),
  [`World::at`](https://docs.rs/worldports/0.3.0/worldports/trait.World.html#method.at) and the
  hooks beside it; for a wrapper part,
  [`Descriptors`](https://docs.rs/worldports/0.3.0/worldports/trait.Descriptors.html),
  [`AsDescriptor`](https://docs.rs/worldports/0.3.0/worldports/trait.AsDescriptor.html),
  [`Leak`](https://docs.rs/worldports/0.3.0/worldports/trait.Leak.html) and
  [`Scheduled`](https://docs.rs/worldports/0.3.0/worldports/trait.Scheduled.html).
- docs.rs, the host:
  [`SiteObserver`](https://docs.rs/worldports-host/0.3.0/worldports_host/trait.SiteObserver.html),
  [`Kernel`](https://docs.rs/worldports-host/0.3.0/worldports_host/trait.Kernel.html) and its
  `# Safety` list, [`TypedCall`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.TypedCall.html),
  [`RawCall`](https://docs.rs/worldports-host/0.3.0/worldports_host/enum.RawCall.html),
  [`RAW_CALLS`](https://docs.rs/worldports-host/0.3.0/worldports_host/constant.RAW_CALLS.html),
  [`RefusedCall`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.RefusedCall.html),
  [`foreign_part!`](https://docs.rs/worldports-host/0.3.0/worldports_host/macro.foreign_part.html),
  [`HostDescriptor`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.HostDescriptor.html),
  [`parts!`](https://docs.rs/worldports-host/0.3.0/worldports_host/macro.parts.html).
- In this guide: [01 Worlds and their parts](01-worlds.md) for `parts!` and the `Kernel` seam;
  [04 Files](04-files.md) for durability and the publish this chapter faults;
  [17 Conformance](17-conformance.md) for checking a world you write;
  [18 How the code is laid out](18-codebase.md), section 3d, for what goes through `Kernel` in every part.
- Man pages: [`fsync(2)`](https://man7.org/linux/man-pages/man2/fsync.2.html) (`EIO`, and what
  a failed sync means for the data), [`errno(3)`](https://man7.org/linux/man-pages/man3/errno.3.html).
