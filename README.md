# worldports

One value, `World`, that carries every door from a program to the outside world: the real one in
production, at zero cost, and any substitute in a test. For
[Linux 7.0 or later](https://github.com/serle/worldports/blob/main/crates/worldports/README.md#platform).

> **Status: experimental.** worldports is under active development, and its API changes often.
> Expect breaking changes in any 0.x release until 1.0.

```rust
use worldports::{Host, prelude::*};

/// The root of a program stores its world; production never names it.
pub struct QuoteReader<W: World = Host> {
    w: W,
}
```

In production `W` is `Host`: zero-sized, most calls the `std` call itself, inlined. In a test it is
the real world with any part replaced: `parts! { clock: ManualClock::at("2026-12-09T14:30:00Z") }`.

The crate's documentation, with the shortest complete program and its test, is its README:
[`crates/worldports/README.md`](https://github.com/serle/worldports/blob/main/crates/worldports/README.md).

## This repository

| Path | What it holds |
|---|---|
| `crates/worldports` | the crate |
| `tests/world/world-tests` | the test binary `world`: every conformance case on `Host`, `parts! {}` and a world implemented outside the crate |
| `tests/world/fixtures/nostd` | `Clock` and `Timestamp` in a `#![no_std]` crate |
| `tests/world/fixtures/onedep` | the README's program, with a one-line dependency |
| `tests/world/fixtures/outside` | `World` and every part implemented through the public API only |
| `xtask` | the lanes: `cargo xtask ci`, `onedep`, `msrv`, `miri`, `docsrs`, `public-api`, `names` |
| `ARCHITECTURE.md` | the codemap and its invariants |
| `.notes/design` | the design notes |

Run `cargo xtask ci` before a change. It runs fmt, clippy, the README's program built alone on the
default features, the tests and doc tests, the docs, each feature alone, the `no_std` fixture,
`cargo deny`, the file-length check and the package list.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/serle/worldports/blob/main/LICENSE-APACHE)
or [MIT license](https://github.com/serle/worldports/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.
