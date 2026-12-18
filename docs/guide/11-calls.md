# Labelled calls, observers and faults: failing the one call a test is about

This chapter teaches how a test makes one particular call of a program fail, or watches it
happen. It covers labelled calls (`sites!` and `w.at(site)`), the observer that a world tells of
each labelled call and each point, and the `Kernel` seam under `Host` seen from the side of a
test that injects faults: `Kernel::enter`, `TypedCall`, `admits_real` and `RawCall`. It builds
the worked example chapter [04](04-files.md) asks for, a durable save whose sync fails with `EIO`
and a service that refuses to report it as saved. It also shows the tool for an answer that is no
error, such as a file read back torn: a wrapper part, built piece by piece. Chapter [01](01-worlds.md) introduced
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

A world has three hooks for labels, which every world writes, if only as empty bodies:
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

There are two places a fault can come from. Which one a test needs depends on the answer it wants.

```text
                    the answer the test wants
                            |
              |                                  |
          an error                      anything else: bytes read back
      (EIO, ENOSPC, ..)                 torn, a success that did nothing
              |                                  |
   a Kernel: enter answers the        replace the part (parts! { fs: .. })
   chosen errno, and the call is      with a wrapper over StdFs that gives
   not made; scoped to a site by      that answer, scoped to a site by the
   the kernel's own observer          wrapper's own observer
              |
              v
   Host::with_kernel(k)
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

- the part must be one of the world's eleven (`clock`, `fs`, `shm`, `env`, `os`, `net`,
  `processes`, `signals`, `loader`, `random`, `threads`), and the call one of its methods
  (an unknown call lists the valid ones: ``error: `fsync` is not a call of fs; its calls: open,
  read, …``);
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

`Sites::linked()` checks the tables once for the binary, and panics for every caller when two
modules declare one name: a test binary links every fixture it has, so one clash fails every
test that reads a site. `Sites::tables()` returns the same tables unchecked and never panics.
A simulator that would refuse only the test naming the clashing site reads that, and checks
with `Sites::check` or by its own rule. `LibraryCalls::linked()` and `LibraryCalls::tables()`
are the same pair for a library's entries.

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
are required methods of `World`, and so are `enter_call` and `leave_call`, the two a library's
own call is told through (section 3h), so a world cannot forget one and lose calls silently. On
the host's side the same five are the methods of `SiteObserver`, which every `Kernel` is. Each is `#[track_caller]`, so
`std::panic::Location::caller()` inside an override names the program's line, not worldports'.
`leave_site` runs from a guard's drop, so it runs even when the call panics.

A world written by hand writes them, empty if it has nothing to tell. The two worlds of
`worldports-host` forward them to the world's kernel. A test need not write a kernel to hear them:
`observed!` puts one of worldports' own under the world, which makes every real call and tells an
`Observer`, a safe trait of the test's. It needs the feature `test_util` of `worldports-host`, so it
belongs under `[dev-dependencies]`:

```text
   observed! { observer: obs, .. }  --->  obs.enter_site / leave_site / reach_point
   (tests only; `observer:` comes first)  and obs.enter / leave, for the calls themselves

   parts! { kernel: k, .. }         --->  k.enter_site / leave_site / reach_point
   Host::with_kernel(k)                   (every Kernel is a SiteObserver; Linux's do nothing)
```

A test that only wants to keep code out of a part needs no observer: `parts! { kernel:
Sandbox::denying(&["fs", "os.munmap"]) }` is the real kernel, panicking at a call of the files
part or at an unmap, with the call's name and arguments in the message.

A name denies the calls *told under that name*, not what a call of another name does underneath.
The world tells each call once, as itself: with `"os.eventfd_read"` denied, `os.eventfd_read_by`
still reads, and with `"fs.read"` denied, `fs.read_to_string` still does; with `"fs"`, `"env"`
and `"os"` denied, `processes.spawn` still searches `PATH`, reads the environment and makes its
pipes, because a part's own work for another part is told to nobody; with `"clock"` denied,
`clock().now()` panics and every timed call (`os.spin_until_by`, `threads.park_by`) still reads
the time for its deadline; with `"loader.open"` denied, `loader.open_set` still loads a set, which
is its own entry; and a raw call of the kernel's (`os().kernel().getpid()`) is no typed
call. `denying(&["fs"])` therefore says "this code makes no call of the `fs` part", not "this
code causes no file access". A name that is no part, no library and no call of either is refused
when the sandbox is made.

**Why every `Kernel` is a `SiteObserver`.** The `enter_site` hook returns nothing: it cannot make
a call fail. A fault needs two halves, one that knows *where* the program is (the observer) and
one that can answer an error (the kernel's `enter`, or a part's method). Making the kernel its
own observer puts both halves in one value with shared state, so a site's fault reaches the
kernel once and at the right call. `parts! { kernel: k }` puts that one kernel under every part it
fills itself. A part you give by hand carries a kernel of its own, or none, and tells that one.

### 3d. The `Kernel` seam, from a fault's point of view

[`Kernel`](https://docs.rs/worldports-host/0.3.0/worldports_host/trait.Kernel.html) is the trait
of system calls under `Host`'s parts (chapter [01](01-worlds.md), section 3e). Four items matter to a
fault.

- **The typed call.** A **typed call** is one method of a part as `Host` implements it
  (`LibcOs::munmap`, `StdFs::write_at`); a **raw call** is one system call underneath
  (`munmap(2)`, `pwrite(2)`). A typed call may make several raw calls.
  [`TypedCall`](https://docs.rs/worldports-host/0.3.0/worldports_host/struct.TypedCall.html) is
  what the kernel is told: `entry()` is its catalogue entry, and its `Display` writes the
  arguments (`12 bytes at 0`), formatted only if the kernel asks. That text is for a person
  reading a trace: it may name numbers of one run (a descriptor, an address, a process's id),
  and its form may change in any release. A journal that must be the same on every run writes
  its own detail and reads only `entry()`, `handle()` and `site()`.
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
  that names the raw call. `RawCall::StdFile` stands for every `std::fs` call `StdFs` makes,
  `RawCall::StdEnv` for every `std::env` call of the environment, and `RawCall::DynamicLinker` for
  every call of the loader into the C library. A call with no error to answer (`env.var`,
  `loader.symbol`) stops the program instead, naming the raw call.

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

### 3e. What `enter` reaches, and what lies under it

Every call of the files part passes through `Kernel::enter`, so a kernel can make any of them
answer any error. What the kernel can do *below* `enter` differs:

| Calls | After `enter` | What a kernel can also do |
|---|---|---|
| storage calls: `read_at`, `write_at`, their `_with` forms, `statx`, `fstat`, `fstatfs`, `fallocate`, `set_len`, `rename_at`, `set_times`, `sync_file_range`, `sync_all`, `sync_data`, the `ioctl` reads | a `Kernel` method (`pread`, `fdatasync`, …) | override the method |
| locks, extended attributes, `open_by_handle_at` | the raw call, if `admits_real(StdFile)` | refuse it, as `Unsupported` |
| waits on a descriptor or a ring (`os.poll_by`, `os.poller_wait_by`, `os.ring_enter_by`, `net.poll_by`) | one wait, if `admits_real` admits it (`Ppoll`, `EpollWait`, `IoUringEnter`) | refuse it, as `Unsupported` |
| whole-file and path calls (`read`, `read_to_string`, `write`, `open_dir`, `open_at`, `unlink_at`, …) | `std::fs`, if `admits_real(StdFile)` | refuse it, as `Unsupported` |
| the environment (`env.var`, `env.vars`, `env.current_dir`, …) | `std::env`, if `admits_real(StdEnv)` | refuse it: `Unsupported` from `current_dir`, a panic from the rest |
| the loader (`loader.open`, `loader.symbol`, `loader.link_map`, …) | the dynamic linker, if `admits_real(DynamicLinker)` | refuse it: a `LoadFailure` from `open` and `open_set`, a panic from the rest |
| a library set's list object (`loader.open_set`) | `Kernel` methods (`memfd_create`, `write`, `fcntl`, `close`), then the dynamic linker | override the methods, or refuse the linker |

[`RAW_CALLS`](https://docs.rs/worldports-host/0.3.0/worldports_host/constant.RAW_CALLS.html) says
the same as data: one row per catalogue entry that reaches a kernel, with the `Kernel` methods the
call may make, or the name a kernel admits or refuses where there is no method (`RawCall::StdFile`,
`RawCall::StdEnv`, `RawCall::DynamicLinker`, `RawCall::Ppoll`).

Of the environment and the loader, `enter` can refuse the three calls that have a failure:
`env.current_dir`, with an error of `getcwd(3)`, and `loader.open` and `loader.open_set`, with
`ENOENT`, `EACCES`, `ENOMEM`, `EMFILE` or `ENFILE`. A refused `open` answers what the linker
answers for a file it could not open: `LoadFailure::Absent` for `ENOENT`,
`LoadFailure::NotLoaded` for the others. A refused `open_set` answers the same for the set's
first member: the refusal is of the whole call, whose members the call's text lists (chapter
[10](10-other-parts.md), section 3f). The lookups and the variables have no failure, so they are
told, counted, and cannot be refused.

Every catalogue entry has a row and passes through `enter`. A call that cannot fail (a lock, a
wait on a word, `os.page_size`, `net.stats`) is there to be counted: its row lists no failure, an
observer cannot refuse it, and a kernel that answers `Err` for it stops the program with a panic
that names the entry. Each wait asks `admits_real` first. A resource's drop passes through `enter`
and `leave` too, under its type's name (`LibcFd::drop`, a row of `RAW_CALLS`): it is made whatever
`enter` answers, and one made inside a call (a descriptor a failed connect closes) is told inside
it. Only the fork guard and the workers skip `enter`. A call made
of others (`net.recv_by`, `os.ring_push_or_submit`, `random.next_u64`) passes through `enter` once,
as itself: a fault on `net.recv` does not reach a `net.recv_by`.

Answer a fault from `enter`, not from `admits_real`. `enter` gives the error the disk would give.
A refusal by `admits_real` is always `Unsupported`, and code that treats `Unsupported` specially (a
fallback for a filesystem without a feature) takes the wrong branch. `admits_real` is for a world
that must never reach the real machine.

### 3f. For an answer that is no error: a wrapper part

`enter` can stop a call with an error. It cannot change what a call answers: a read that gives back
half the file, or a write that says "done" and wrote nothing. For those, replace the part, not the
kernel. A **wrapper part** is a part of the test's own that forwards each call to `Host`'s part,
`StdFs`, and changes the answer where the test asks. It goes into a world with `parts! { fs: .. }`,
and it is also the world's observer (`observer: ..`), so it knows which site the program is in.

```text
   observed! { observer: wrapper.clone(), fs: wrapper }
     w.at(sites::LOAD).read_to_string(&path)
        |-- enter_site  -> wrapper arms           (it is the observer)
        |-- wrapper.read_to_string(&path)
        |      StdFs.read_to_string: the real read
        |      armed? -> the first half of it
        '-- leave_site  -> wrapper disarms
     every other call: wrapper -> StdFs, the real one
```

Reach for a kernel first: it keeps all of `Host`'s own code under the fault, and it is a dozen
lines. A wrapper costs more plumbing, which section 3g takes apart.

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
writes all of it from one line. For one resource, `foreign_part! { part: TornLoad, resources:
[WrappedFile, WrappedDir] }` expands to impls of this shape:

```text
   // the wrapper's file, named to each of Host's parts: a foreign descriptor
   impl<C: Clock, K: Kernel> AsDescriptor<LibcOs<C, K>> for WrappedFile {
       fn as_descriptor(&self) -> HostDescriptor<'_> { HostDescriptor::FOREIGN }   // EBADF
   }
   ... the same for StdFs, LibcNet, LibcProcesses, LibcSignals and PosixShm

   // each of Host's resources, named to the wrapper: "none of mine"
   impl AsDescriptor<TornLoad> for std::fs::File {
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
its own beside the macro: `impl<C: Clock, K: Kernel> Scheduled<LibcThreads<C, K>> for TornLoad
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

### 3h. A library's own calls

So far every call was one of the world's own: a file's sync, a clock's read. A library that binds
a C library (a network card's driver, a GPU runtime) has calls of its own, which no part of the
world knows: `ibv_post_send`, say. A test wants the same three things of them: to count them, to
refuse one with the library's own failure, and to stop the program at one. A **library call** is
how the library gets that: it declares the function once, and makes each call through the world.

**Declaring an entry.** An entry is a type that says what a test needs to know of the function,
and no more:

```text
   pub enum post_send {}                               the entry: a type with no value
   impl Call for post_send        ENTRY  "ibverbs.post_send"   <library>.<name>, never a part's name
   impl LibraryCall for post_send
       Handle           u64       what the call is made on (a queue's number); () for nothing
       Returned         c_int     what the C function returns
       Fails            ByCode    its convention: how a failure is told apart from an answer
       CODES            [("ENOMEM", 12)]   the failures a test may ask for, by name
       MAY_WAIT         false     whether it may wait for something outside the thread
       MOVES_OWNERSHIP  true      whether it creates, hands over or destroys something
```

**One handle per call.** A call is made on one handle: the thing whose lifetime the call belongs
to. An observer reads it as one number (`TypedCall::handle`), by which it tells one queue or
stream from another and counts each one's calls. A C function that takes a second thing is still
a call on one of them, and the other is an ordinary argument, given in `.args(..)`:

```text
   stream_create(context)                 handle: the context   (no stream exists yet)
   stream_write(context, stream, bytes)   handle: the stream    args: "context 0x7f001000, 512 bytes"
   stream_destroy(context, stream)        handle: the stream    args: "context 0x7f001000"
```

The stream is created, written and destroyed, so its calls belong to it; the context it lives in
is told as text. `Handle` is implemented for raw pointers, `NonNull`, the unsigned integers a C
library hands out, and `()` for a call made on nothing; a library may write a handle type of its
own (a newtype over its stream's pointer) and implement `Handle` for it.

A **convention** is the rule by which a C function reports failure. worldports has the common
ones, and a library writes its own `Convention` for any other:

| Convention | The function fails by returning | Example |
|---|---|---|
| `ByCode` | the error number itself, 0 for success | `pthread_create`, `ibv_post_send` |
| `NegatedErrno` | the error number, negated | `ibv_poll_cq`, most kernel-style APIs |
| `MinusOneErrno` | -1, with the number in `errno` | `read(2)` and its kin |
| `NullErrno` | a null pointer, with the number in `errno` | `ibv_create_qp` |
| `CannotFail` | nothing: the function has no failure | a getter |

`library_calls! { "libibverbs.so.1": [post_send, poll_cq] }` checks the entries where they are
declared (a name that is a part's, a failure listed twice, a function that returns nothing and
claims to fail: each is an error in `cargo check`), and links them into a test build for a
simulator to read. The key is the file the functions are in, or `none` for the program's own code.

**Making the call.** The library's wrapper makes the C call inside `run`:

```rust
use std::{ffi::c_int, io, num::NonZeroI32, sync::{Arc, Mutex}};

use worldports::{ByCode, Call, Code, LibraryCall, Verdict, prelude::*};
use worldports_host::{Ended, Host, Observer, TypedCall, observed};

/// The entry of the card's send.
#[expect(non_camel_case_types, reason = "named as the C function it declares")]
pub enum post_send {}
impl Call for post_send {
    const ENTRY: &'static str = "card.post_send";
}
impl LibraryCall for post_send {
    type Handle = u64;
    type Returned = c_int;
    type Fails = ByCode;
    const CODES: &'static [Code] = &[("ENOMEM", NonZeroI32::new(12).unwrap())];
    const MAY_WAIT: bool = false;
    const MOVES_OWNERSHIP: bool = true;
}
worldports::library_calls! { none: [post_send] }

/// Stands in for the C function: it always sends.
fn card_post_send(_queue: u64, _quote: f64) -> c_int {
    0
}

/// A queue of the card, opened in a world.
struct Queue<W: World> {
    w: W,
    number: u64,
}

impl<W: World> Queue<W> {
    /// Posts one SPX quote.
    #[track_caller]
    fn post(&self, quote: f64) -> io::Result<()> {
        let answer = self.w.call::<post_send>(self.number).args(format_args!("{quote}")).run(
            #[inline(always)]
            || card_post_send(self.number, quote),
        );
        match answer {
            0 => Ok(()),
            code => Err(io::Error::from_raw_os_error(code)),
        }
    }
}

/// Refuses the second post, and keeps how each call ended.
#[derive(Default)]
struct SecondFails(Mutex<(u32, Vec<Ended>)>);

impl Observer for SecondFails {
    fn enter(&self, call: &TypedCall<'_>) -> Verdict {
        if !call.is::<post_send>() {
            return Verdict::Run;
        }
        let mut seen = self.0.lock().expect("never poisoned");
        seen.0 += 1;
        if seen.0 == 2 { call.refusal("ENOMEM") } else { Verdict::Run }
    }
    fn leave(&self, call: &TypedCall<'_>, end: Ended) {
        if call.is::<post_send>() {
            self.0.lock().expect("never poisoned").1.push(end);
        }
    }
}

fn main() {
    let observer = Arc::new(SecondFails::default());
    let queue = Queue { w: observed! { observer: Arc::clone(&observer) }, number: 7 };
    let answers = [queue.post(5912.25), queue.post(5912.5), queue.post(5912.75)].map(|a| a.map_err(|e| e.raw_os_error()));
    assert_eq!(answers, [Ok(()), Err(Some(12)), Ok(())]);
    // The refused call was not made, so it was not left: two ends for three calls.
    assert_eq!(observer.0.lock().expect("never poisoned").1, [Ended::Ok, Ended::Ok]);

    // On `Host` nobody is asked: the call compiles to `card_post_send` itself.
    let plain = Queue { w: Host, number: 7 };
    assert!(plain.post(5913.0).is_ok());
}
```

What happened to the second post: the observer answered `Verdict::Refuse(ENOMEM)`, so the closure
never ran, and `run` returned what the entry's convention makes of `ENOMEM` (`ByCode`: 12). The
wrapper read 12 as it reads any answer, and the program saw the card's own "no memory", with no
card.

**The rules a library keeps:**

- **One call, one `run`.** Everything the C function does happens inside the closure. The closure
  is marked `#[inline(always)]`, and so is a helper it is passed through: that is what makes the
  call on `Host` the bare call, with no instruction added.
- **`run` or `run_always`.** `run` may be refused, so its caller handles a failure it did not
  cause. A call nobody can handle the failure of (one in a `Drop`, or one that undoes a
  half-finished setup) is made with `run_always`: it is made whatever an observer answers, and a
  verdict other than `Run` is reported by a panic after the call, so that a fault that never
  happened does not pass for one that did.
- **`MOVES_OWNERSHIP` is `true` for a call that creates, hands over or destroys.** Such a call can
  be refused (nothing happened), and cannot be answered `RunThenReport` (made, then reported as
  failed): the program would drop a thing that exists, or keep one that does not.
- **`CODES` are a promise to tests.** A test may refuse the call only with a failure the entry
  lists; any other verdict panics and names the entry. An entry that can fail and lists none is
  told when it fails, and cannot be refused.
- **A convention may be asked at any time.** worldports asks it for a failure's code after the
  call, and to make a failed answer for a refusal. A world call made while it is asked is told to
  nobody (`asking_convention()`), so a convention makes none, and reads only the answer it is
  given and the thread's `errno`.
- **`.args(format_args!(..))` is for a log.** It is formatted only when an observer asks, but
  its argument expressions are evaluated on every call: pass values the wrapper already has.

**Labelling one.** A site labels a library's call as it does a part's, by the library's alias:

```text
   use my_rdma_bindings as rdma;                        at module level
   sites! { quotes.publish: rdma.post_send }            <alias>.<call>: `rdma::post_send`, an entry
   w.at(sites::PUBLISH).call(queue).run(|| ..)          the labelled call
```

The alias is one word, and it stands at module level: `sites!` writes a module, and a module
does not see a `use` made inside the function it is written in. A longer path is written
`call(my::bindings::post_send)`.

### 3i. A descriptor crossing to a library and back

A device library does not only take numbers and pointers: it takes descriptors. An RDMA
registration of a dma-buf *reads* a descriptor's number and keeps nothing. A GPU's
external-memory import *takes* the descriptor and closes it itself. A GPU's export *hands one
out*, which the program then owns. In code generic over the world none of the three can be
written with `OwnedFd` and `AsFd`, because a world's descriptor is the world's own type
(`FdOf<W>`), and a simulated world's is not a descriptor of the kernel at all. The contract has
a word for each direction:

```text
   the world's resource                       a library
   --------------------                       ---------
   fd.lend_fd()?           BorrowedFd  ---->  reads the number, keeps nothing
                                              (the world still closes it)

   fd.into_owned_fd()      OwnedFd     ---->  keeps it and closes it
                                              (the world closes nothing)

   os.adopt_fd(owned)      FdOf<W>     <----  hands one out
                                              (the world closes it from here on)
```

| Direction | Word | A world over the kernel | A simulated world | An observer sees |
|---|---|---|---|---|
| lend | `LendFd::lend_fd(&self) -> io::Result<BorrowedFd<'_>>` | the descriptor, always | the real descriptor behind the resource where it keeps one (an eventfd or socket it made for a library it serves from fakes); otherwise `Unsupported`: a number of its own table means nothing to real code | nothing: lending is not a call. The library call the number goes to is the world call |
| give away | `IntoOwnedFd::into_owned_fd(self)` | asks `Kernel::hand_over`, then the `OwnedFd` | refuses, and hands the resource back (`IntoOwnedFdError::into_inner`): it journals the close and counts the descriptor at its end | `hand_over`, on `Host` |
| adopt | `Os::adopt_fd(owned) -> Result<Self::Fd, HandBackError<OwnedFd>>` | its own handle over the descriptor, made non-blocking and marked by kind | keeps the real descriptor as an opaque resource it counts and closes at its end, or refuses with `Unsupported`; either way the `OwnedFd` has one owner | the call `os.adopt_fd`, with the number; its refusal hands the `OwnedFd` back |

A crate above writes one bound, `W: ShareFds`, for "this world's descriptors and files are
lent and given away"; adoption needs no bound, since it is a call every world has:

```rust
use std::os::fd::{AsRawFd, OwnedFd};

use worldports::{FdOf, IntoOwnedFd, LendFd, MemfdFlags, ShareFds, prelude::*};
use worldports_host::Host;

/// What a block of memory does with its backing descriptor.
fn crossings<W: ShareFds>(w: &W) -> std::io::Result<FdOf<W>> {
    let fd = w.os().memfd_create(c"block", MemfdFlags::CLOEXEC)?;
    // Lent: a registration call reads the number; the block keeps the descriptor.
    let number = fd.lend_fd()?.as_raw_fd();
    assert!(number >= 0);
    // Given away: an import call takes it. A world that refuses hands the resource back.
    let owned: OwnedFd = match fd.into_owned_fd() {
        Ok(owned) => owned,
        Err(refused) => return Ok(refused.into_inner()),
    };
    // Adopted: a descriptor from outside (here, the one just given away) becomes the world's.
    w.os().adopt_fd(owned).map_err(|refused| refused.error)
}

crossings(&Host)?;
# Ok::<(), std::io::Error>(())
```

**Whose descriptor is it?** A descriptor a library hands out is the library's, or the
caller's `OwnedFd`, until it is adopted: the world does not know it, an observer has not seen
it, and nothing of the world closes it. `LibraryFd` is the borrowed form of the same thing, for
a descriptor the library keeps (a completion channel): it is named in calls and never owned.
`adopt_fd` is the one way a descriptor from outside becomes a resource.

**Fork.** A lent number names the same description in a forked child, as every descriptor
does; a descriptor given away follows the library's fork rule, not the world's; an adopted one
follows the world's, as one it made does. Adoption sets `O_NONBLOCK` on the description, which
every holder of that description shares: adopt a descriptor the program alone holds.
[`conformance::descriptor_crossing`](https://docs.rs/worldports/0.3.0/worldports/conformance/index.html)
checks all three on any world with the bound.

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

### 4b. An answer no refusal can give: the load that reads a torn file

At start-up the service reads the last saved close. A missing file means "no close yet". A file cut
short must stop the start: `5912.25` torn to `591` still parses as a number, and is the wrong one.
So the service ends each close with a newline, and takes a close without one for torn. The test
needs a read that *succeeds* with half the file, which no `Err` from `enter` can give, so it
replaces the files part with the wrapper of sections 3f and 3g.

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
use worldports_host::{Host, Kernel, LibcThreads, Observer, StdDir, StdFs, foreign_part, observed};

worldports::sites! {
    closes.load: fs.read_to_string,
}

/// The last saved level, or `None` when none was ever saved. A torn close is an error.
fn last_close<W: World>(w: &W, path: &Path) -> io::Result<Option<String>> {
    match w.at(sites::LOAD).read_to_string(path) {
        Ok(text) => match text.strip_suffix('\n') {
            Some(level) => Ok(Some(level.to_owned())),
            None => Err(io::Error::new(io::ErrorKind::InvalidData, "the close is torn")),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// `Host`'s files, except that a read inside `closes.load` answers half of what it read.
#[derive(Clone, Default)]
struct TornLoad {
    armed: Arc<AtomicBool>,
}

// Step 2: its own resources, newtypes the world can tell from `Host`'s.
struct WrappedFile(std::fs::File);
struct WrappedDir(StdDir);
// The marker `Fs` asks of a file and a directory: `.leak()` forgets, the default.
impl Leak for WrappedFile {}
impl Leak for WrappedDir {}

// Step 1: what it reads from a resource: a borrowed descriptor of its own, or `None`.
impl Descriptors for TornLoad {
    type Descriptor<'a> = Option<BorrowedFd<'a>>;
    fn library_descriptor<'a>(fd: &'a LibraryFd<'_>) -> Option<BorrowedFd<'a>> {
        Some(fd.as_fd())
    }
}
impl AsDescriptor<TornLoad> for WrappedFile {
    fn as_descriptor(&self) -> Option<BorrowedFd<'_>> {
        Some(self.0.as_fd())
    }
}
impl AsDescriptor<TornLoad> for WrappedDir {
    fn as_descriptor(&self) -> Option<BorrowedFd<'_>> {
        Some(self.0.as_fd())
    }
}
// Step 3: how `Host`'s other parts see these resources, and how this part sees theirs.
foreign_part! { part: TornLoad, resources: [WrappedFile, WrappedDir] }
// Step 4: its calls block in the kernel, as `StdFs`'s do: it sits beside `Host`'s threads only.
impl<C: Clock, K: Kernel> Scheduled<LibcThreads<C, K>> for TornLoad {}

impl Observer for TornLoad {
    fn enter_site(&self, site: &'static str, _call: &'static str) {
        self.armed.store(site == "closes.load", Ordering::Relaxed);
    }
    fn leave_site(&self) {
        self.armed.store(false, Ordering::Relaxed);
    }
}

impl Fs for TornLoad {
    type File = WrappedFile;
    type Dir = WrappedDir;
    fn reach(&self) -> Reach {
        Reach::REAL // every call that is made is the real one
    }
    fn read_to_string(&self, path: impl AsRef<Path>) -> io::Result<String> {
        let mut text = StdFs.read_to_string(path)?;
        if self.armed.load(Ordering::Relaxed) {
            text.truncate(text.len() / 2);
        }
        Ok(text)
    }
}

fn main() -> io::Result<()> {
    let path = std::env::temp_dir().join(format!("guide-calls-load-{}", std::process::id()));

    // Nothing saved yet: "no close", on the real machine.
    assert_eq!(last_close(&Host, &path)?, None);

    // A saved close is read back.
    Host.fs().write(&path, "5912.25\n")?;
    assert_eq!(last_close(&Host, &path)?.as_deref(), Some("5912.25"));

    // The read answers half of it: an error, not the level 591.
    let fs = TornLoad::default();
    let w = observed! { observer: fs.clone(), fs: fs };
    assert_eq!(last_close(&w, &path).unwrap_err().kind(), io::ErrorKind::InvalidData);
    Host.fs().remove_file(&path)
}
```

Notice that the wrapper implements only the one call the service makes; any other call on it
answers `Unsupported`, the `Fs` trait's default, so a test learns at once if the code under test
grew a call the wrapper does not forward. And notice the price against 4a: a kernel is a dozen
lines and keeps all of `Host`'s code under the fault, while a wrapper needs its own resource
types and the four traits of section 3g. Use a wrapper only for an answer that is no error.

-----

## 5. Usage

**Recording what a library did, with an observer.** An `observed!` world whose observer journals
each labelled call and point; every part is the real one.

```rust
use std::{any::Any, io, sync::{Arc, Mutex}};

use worldports::prelude::*;
use worldports_host::{Host, Observer, observed};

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

impl Observer for Journal {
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
    publish(&observed! { observer: journal.clone() }, &path, 5912.25)?;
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
not the entry, picked the call. `Host::with_kernel` tells its kernel of every site.

**Asking what a call is made of, and refusing the real one.** `RAW_CALLS` answers the first
question. The second is `admits_real`'s: a refusal there is not the disk's error, but "this kernel
does not let that call reach the machine".

```rust
use std::{io, sync::{Arc, atomic::{AtomicBool, Ordering}}};

use worldports::{Reach, fs_calls, prelude::*};
use worldports_host::{Host, Kernel, RawCall, RawCalls, RefusedCall, SiteObserver};

worldports::sites! {
    closes.load: fs.read_to_string,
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
    // A sync is a method a kernel can override; a whole-file read is `std::fs`'s, with none.
    let made_of = |row: Option<&RawCalls>| row.expect("it reaches the kernel").calls;
    assert_eq!(made_of(RawCalls::of::<fs_calls::SyncData>()), [RawCall::Fdatasync]);
    assert_eq!(made_of(RawCalls::of::<fs_calls::ReadToString>()), [RawCall::StdFile]);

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

Notice the error: `Unsupported`, naming `std_file`. It says who refused, which is what a simulator
wants of a call it forgot to model. For `EIO`, answer from `enter`, as section 4a does.

**Changing a library's data at a payload point.** A point with a payload hands the observer a
`&mut dyn Any`; the test downcasts it and drives the library into a state its feed rarely
produces.

```rust
use std::any::Any;

use worldports::prelude::*;
use worldports_host::{Host, Observer, observed};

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

impl Observer for EmptyBatch {
    fn reach_point(&self, point: &'static str, payload: Option<&mut dyn Any>) {
        if point == "feed.before_send" && let Some(batch) = payload.and_then(|p| p.downcast_mut::<Vec<f64>>()) {
            batch.clear();
        }
    }
}

fn main() {
    assert_eq!(last_quote(&Host, vec![5912.25, 5912.5]), Some(5912.5));
    assert_eq!(last_quote(&observed! { observer: EmptyBatch }, vec![5912.25, 5912.5]), None);
}
```

Notice that the payload's type is written in the table, `point(Vec<f64>)`, so `reach_with` accepts
only a `Vec<f64>`; the observer still checks the type with `downcast_mut`, because it hears every
point of every library.

-----

## 6. Guarantees and limits

**worldports promises:**

- A labelled call is the part's own call: `w.at(site).call(..)` calls `w.<part>().call(..)` with
  the same arguments, between `enter_site` and `leave_site`. On `Host`, and on a `parts!` world
  given no `kernel:`, the hooks are empty and inlined, and the view compiles to the call.
- A site labels only the call it was declared for (a compile error otherwise), and `sites!`
  refuses an unknown part or call, a library named as a part, and two sites with one constant.
- `leave_site` runs after the call returns or unwinds.
- A release build without `site_tables` carries no site table and no site name.
- On `Host`, an `Err` from `Kernel::enter` is the typed call's answer and no raw call is made; a
  refusal through `admits_real` answers `Unsupported` carrying `RefusedCall`.
- `Host::with_kernel(k)` tells `k` of every site and point; a `parts!` world tells its `kernel:`.
- A call that is entered and not refused is left exactly once, a library's and a system's alike.
  One that unwinds (its closure panicked, or a spin's predicate did) is left as the panic passes:
  an observer is told `Ended::Panicked`, a kernel `leave_unwound`.
- An observer's hook is also called on a thread that is unwinding: `leave` for the call the panic
  passes, and the hooks of each drop the unwinding runs. A panic of the observer's there (an
  assertion, a poisoned lock) does not end the process: the observed world catches it, the test
  sees the first panic, and the caught one is raised by the world's next call on a thread that is
  not unwinding, or when the world is dropped.
- A resource's drop is told under its type's name (`LibcFd::drop`), as a call that must run. It
  releases through its kernel and is left even when the kernel's `enter` panics.

**It does not promise:**

- That every call can be faulted by a kernel. A call with no failure (a variable's read, a
  symbol's lookup, a lock, a wait on a word) is told and cannot be refused, and neither can a
  resource's drop. `CallFacts::system(entry)` lists the failures a call may be refused with.
- A changed answer. A kernel can answer an error in a call's place; for a read that succeeds with
  the wrong bytes, replace the part (sections 3f, 3g and 4b).
- That an observer's state is per thread. `enter_site` and `leave_site` are called on the calling
  thread, but a flag shared behind an `Arc` is seen by every thread: a call another thread makes
  while the site is open is faulted too. A test with several threads keys the flag by thread
  (`std::thread::current().id()`) or runs the faulted code on one thread.
- The inner calls of a call made of others. `net.recv_by` is told once, as itself, however many
  times it looks: a kernel that counted `net.recv` under it in 0.3 now sees none. The same holds
  for the other `_by` forms, `os.ring_push_or_submit`, `random.next_u64` and `random.stream`.
- Facts for a drop. A release's entry has no part prefix (`LibcFd::drop`, not `os.close`), and
  `CallFacts::system` answers `None` for it: a table keyed by `<part>.<call>` skips an entry
  with no dot.
- The drop, in a forked child, of a handle its parent made. Every handle whose drop tells its
  kernel remembers the process that made it; dropped in any other, it tells no kernel, yours or
  an observer's: no `enter`, no `leave`, no `leak`, no raw call. A descriptor, a mapping, a
  shared region, a poller and a thread's handle release the child's copy straight through the
  system; a ring and a child are left as they are. A handle the child makes itself tells its
  kernel as in any process.
- Anything else in a forked child of an observed world: the observer is told nothing there,
  since a lock of its own that another thread held at the fork stays held.
- A worker in an observed world: `fork_worker_by` answers `WorkerError::Unavailable` there.
- That a label means anything to a world that ignores it: a world of your own whose hooks
  are empty makes labelled calls as plain calls.

-----

## 7. Checklist

- Is each call whose failure your tests must cover labelled with a site, named
  `<library>.<site>` after the library that makes it?
- Is each place a test may need to stop or alter the program, with no call there, a `point` or
  `point(T)`?
- Does the test want an error? Answer it from a kernel's `enter`. Another answer, such as half a
  file? Use a wrapper part.
- Does your faulting kernel or wrapper arm in `enter_site` and disarm in `leave_site`, so it fires
  at the labelled call and nowhere else?
- In a `parts!` world, is the faulting kernel given as `kernel:`, and to each part you build by hand?
- Does the faulting code answer its error *before* any effect, never after it?
- Does the code under test handle `Unsupported` and real I/O errors as different answers?
- Does each C call of your library run inside one `run`, with the closure `#[inline(always)]`,
  and each call in a `Drop` inside `run_always`?
- Does each entry list in `CODES` every failure a test should be able to ask for, and say
  `MOVES_OWNERSHIP` truthfully?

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
