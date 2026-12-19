# worldports-macros

The proc macro behind [`worldports::sites!`](https://github.com/serle/worldports/tree/main/crates/worldports),
which a library writes to name the world calls a test may fault or count. For Linux 7.0 or later.

> **Status: experimental.** Expect breaking changes in any 0.x release until 1.0. This crate
> has no API of its own: its macro's input and output change with `worldports`, which pins it
> exactly.

Use it through [worldports](https://github.com/serle/worldports/tree/main/crates/worldports), whose default feature `macros` brings
it in; do not depend on it directly.

```toml
[dependencies]
worldports = { git = "https://github.com/serle/worldports" }
```

```rust,ignore
worldports::sites! {
    quotes.save: fs.sync_all,
    quotes.published: point,
}
```

`worldports::sites!` documents the table: its rows, the module it writes, and every error it
reports. The crate depends on `syn`, `quote` and `proc-macro2` only.

## Links

[worldports](https://github.com/serle/worldports/tree/main/crates/worldports) ·
[CHANGELOG.md](https://github.com/serle/worldports/blob/main/CHANGELOG.md)

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/serle/worldports/blob/main/LICENSE-APACHE)
or [MIT license](https://github.com/serle/worldports/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.
