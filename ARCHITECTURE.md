# Codemap

worldports is one shipping crate and the test-only packages that check it. The design is
`.notes/design/WORLDPORTS.md`; its §09 is the source of this map.

## Crates

| Crate | Role | What it is |
|---|---|---|
| `crates/worldports` | surface | `World`, its parts, `Host`, `Parts`, `parts!`, the clocks, `Timestamp`, the kernel floor |
| `tests/world/world-tests` | tests | the one test binary of the tier, `world` |
| `tests/world/fixtures/nostd` | fixture | `Clock` and `Timestamp` build in a `#![no_std]` crate |
| `tests/world/fixtures/onedep` | fixture | the README's program, with a one-line dependency |
| `tests/world/fixtures/outside` | fixture | `World` and every part, implemented through the public API only |
| `xtask` | bin | the lanes |

Every package under `tests/` is `publish = false`, version `0.0.0`, and is reached only as a
dev-dependency or by a lane.

## Inside `crates/worldports`

| Module | Holds |
|---|---|
| `prelude` | the traits a caller needs in scope, re-exported: `World`, `Clock`, `Spawn`, `Fs`, `Env` |
| `clock` | `Clock`, `Spawn`, `ProcessClock`, `ClockJoin`; `SystemClock`, `ManualClock`, `Timestamp` |
| `world` | `World`; the parts `Fs` and `Env` with `StdFs` and `StdEnv`; `Host`; `Parts` and `parts!` |
| `kernel` | `KernelVersion`, `KernelTooOld`, the running kernel read once, the debug backstop |

`lib.rs` re-exports only. Without the `std` feature only `clock`'s `Clock` and `Timestamp` build.

## Invariants

- worldports depends on no test framework and no simulator, and nothing in it names one.
- Only `kernel` calls `libc` (`uname`), and it is the only module with `unsafe`.
- `Host` and `Parts::host()` are zero-sized (`const` assertions beside each type).
- No part call carries a check in a release build: the kernel floor is read by `Host::checked`,
  `World::check_kernel`, and in debug builds by `Host::fs`.
- With `std`, the crate builds on Linux (`x86_64`, `aarch64`) only: anything else is a
  `compile_error!`.
- A `tests/` package is never a normal or build dependency of a crate in `crates/`.
