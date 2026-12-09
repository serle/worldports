# Changelog

All notable changes to worldports are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows
[Semantic Versioning](https://semver.org/) with the 0.x rule: a minor version may break.

## [0.1.0] - 2026-12-09

> **Status: experimental.** worldports is under active development, and its API changes often.
> Expect breaking changes in any 0.x release until 1.0. If you depend on it now, pin an exact
> version (`worldports = "=0.1.0"`).

The first release: a program can store a world, read time, its environment and whole files
through it, and a test can replace any of them.

### Added

- `World`, the trait of a world, with three parts: `clock()`, `fs()` and `env()`, and the kernel
  check `check_kernel()`.
- `Host`, the production world: zero-sized, a type and a constant of the same name, with
  `Host::new()`, `Host::checked()` (refuses a kernel older than Linux 7.0) and
  `Host::<C>::default()` for another process clock.
- `Parts`, a world composed from parts with public fields, `Parts::host()`, and the `parts!`
  macro, which fills every part not named with `Host`'s.
- `worldports::prelude`: the traits a program needs in scope to call the parts' methods
  (`World`, `Clock`, `Spawn`, `Fs`, `Env`), and nothing else.
- Time: `Clock` (builds without `std`), `Spawn`, `ClockJoin`, `ProcessClock`,
  `SystemClock` (the wall clock, with deadlines waited in real time), `ManualClock`, `Timestamp`
  (builds without `std`; RFC 3339 text, refusing dates that do not exist and offsets past
  `±23:59`) and `ParseTimestampError`.
- Files: `Fs` with the whole-file calls `read`, `read_to_string`, `write`, `read_dir`,
  `metadata`, `create_dir_all`, `remove_file` and `rename`; `StdFs`; `DirEntry`, `Metadata`,
  `FileKind` and `FileId`, each with a public constructor.
- Environment: `Env` with `var`, `var_os`, `vars` and `temp_dir`; `StdEnv`.
- The kernel floor: `KernelVersion` and `KernelTooOld`.
- Features: `std` (default) and `serde` (`Deserialize` for `Timestamp`).

### Notes for implementors

The part traits are open. While worldports is 0.x, a new method on a part is required: the next
minor release adds parts to `World` and file handles to `Fs`, and every implementor adds them.
Callers are unaffected.

[0.1.0]: https://github.com/serle/worldports/releases/tag/v0.1.0
