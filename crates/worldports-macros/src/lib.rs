#![doc = include_str!("../README.md")]

mod calls;
mod sites;

use proc_macro::TokenStream;

/// Writes a library's module `sites`: `sites_impl! { krate: $crate; quotes.save: fs.sync_all }`.
/// Reached only through `worldports::sites!`, which documents the table.
#[doc(hidden)]
#[proc_macro]
pub fn sites_impl(input: TokenStream) -> TokenStream {
    sites::expand(input.into()).into()
}

/// Expands to every call a site may label, as catalogue entries (`&["fs.open", …]`), so a test
/// checks this crate's list against the contract's call markers.
#[doc(hidden)]
#[proc_macro]
pub fn call_entries(_input: TokenStream) -> TokenStream {
    calls::entries().into()
}

/// Expands to every part name a library's name may not take (`&["fs", …, "store"]`), so a test
/// checks the list against `World`'s parts.
#[doc(hidden)]
#[proc_macro]
pub fn part_names(_input: TokenStream) -> TokenStream {
    calls::part_names().into()
}
