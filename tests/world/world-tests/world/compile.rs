//! Misuse that must not compile, each with the compiler's message pinned in `ui/*.stderr`.
//!
//! Doors: none; these pin the surface's diagnostics.

#[test]
fn misuse_is_refused_with_its_message() {
    trybuild::TestCases::new().compile_fail("ui/*.rs");
}
