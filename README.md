# worldports

One value, `World`, that carries every door from a program to the outside world: the real one in
production, at zero cost, and any substitute in a test. The contract is one crate, `worldports`;
the real world is another, `worldports-host`, which a simulator replaces. For
[Linux 7.0 or later](https://github.com/serle/worldports/blob/main/crates/worldports/README.md#platform).

> **Status: experimental.** worldports is under active development, and its API changes often.
> Expect breaking changes in any 0.x release until 1.0.

```rust
use worldports::prelude::*;
use worldports_host::Host;

/// The root of a program stores its world; production never names it.
pub struct QuoteReader<W: World = Host> {
    w: W,
}
```

In production `W` is `Host`: zero-sized, most calls the `std` or system call itself, inlined. In a
test it is the real world with any part replaced:
`parts! { clock: ManualClock::at("2026-12-09T14:30:00Z") }`, or a world of its own.

Each crate's README is its documentation:
[`crates/worldports/README.md`](https://github.com/serle/worldports/blob/main/crates/worldports/README.md)
(the contract, and implementing a world) and
[`crates/worldports-host/README.md`](https://github.com/serle/worldports/blob/main/crates/worldports-host/README.md)
(the production world, and replacing its parts in a test).

## This repository

| Path | What it holds |
|---|---|
| `crates/worldports` | the contract: traits and value types, no implementation and no libc |
| `crates/worldports-host` | the reference implementation: `Host`, its parts, the clocks, `parts!` |
| `crates/worldports-macros` | the proc macro behind `worldports::sites!` |
| `tests/world/world-tests` | the test binary `world`: every conformance case on `Host`, `parts! {}` and a world built from the contract alone |
| `tests/world/fixtures/nostd` | `Clock` and `Timestamp` in a `#![no_std]` crate |
| `tests/world/fixtures/onedep` | the README's program, with one line for each crate and one labelled call |
| `tests/world/fixtures/outside` | a whole world, every part, built from the contract alone |
| `xtask` | the lanes: `cargo xtask ci`, `onedep`, `release-scan`, `msrv`, `miri`, `docsrs`, `public-api`, `names` |
| `ARCHITECTURE.md` | the codemap and its invariants |
| `.notes/design` | the design notes |

Run `cargo xtask ci` before a change. It runs fmt, clippy, the contract's boundary (its
dependencies, and no name of an implementation), the README's program built alone on the default
features, the tests and doc tests, the docs, each feature alone, the `no_std` fixture,
`cargo deny`, the file-length check, the package lists, and the release scan (a release build of
the README's program holds no site table and no fork handlers it did not ask for).

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/serle/worldports/blob/main/LICENSE-APACHE)
or [MIT license](https://github.com/serle/worldports/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.
