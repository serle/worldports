//! The calls of the small parts, each made once at a site.

use worldports::{LoadFlags, World, conformance::Breach, env_calls, loader_calls, prelude::*, random_calls};

use super::{Lines, told};

/// The randomness; its answer is the lines the calls were made on.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn random<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let _ = told!(lines, w, random_calls::Fill, fill(&mut [0; 8]));
    let _ = told!(lines, w, random_calls::NextU64, next_u64());
    let _ = told!(lines, w, random_calls::Stream, stream(5912));
    Ok(lines.text())
}

/// The environment; its answer is the lines the calls were made on.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn env<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let _ = told!(lines, w, env_calls::ArgsOs, args_os());
    let _ = told!(lines, w, env_calls::Var, var("SPX_FEED_DIR"));
    let _ = told!(lines, w, env_calls::VarOs, var_os("SPX_FEED_DIR"));
    let _ = told!(lines, w, env_calls::Vars, vars());
    let _ = told!(lines, w, env_calls::TempDir, temp_dir());
    let _ = told!(lines, w, env_calls::CurrentDir, current_dir());
    Ok(lines.text())
}

/// The loader, on the C library every process has loaded; its answer is the lines the calls were
/// made on.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn loader<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let libc = told!(lines, w, loader_calls::InProcess, in_process(c"libc.so.6")).expect("the C library is loaded");
    let _ = told!(lines, w, loader_calls::MainProgram, main_program());
    let getpid = told!(lines, w, loader_calls::Symbol, symbol(libc, c"getpid")).expect("the C library defines getpid");
    let _ = told!(lines, w, loader_calls::VersionedSymbol, versioned_symbol(libc, c"getpid", c"WORLDPORTS_9"));
    let _ = told!(lines, w, loader_calls::GlobalSymbol, global_symbol(c"getpid"));
    let _ = told!(lines, w, loader_calls::GlobalVersionedSymbol, global_versioned_symbol(c"getpid", c"WORLDPORTS_9"));
    let object = told!(lines, w, loader_calls::ObjectOf, object_of(libc));
    let _ = told!(lines, w, loader_calls::ObjectAt, object_at(getpid));
    let _ = told!(lines, w, loader_calls::IsUndefinedAt, is_undefined_at(getpid));
    let _ = told!(lines, w, loader_calls::FileOf, file_of(object));
    let _ = told!(lines, w, loader_calls::MappedFileAt, mapped_file_at(getpid));
    let _ = told!(lines, w, loader_calls::SymbolAt, symbol_at(getpid));
    let _ = told!(lines, w, loader_calls::LinkMap, link_map());
    // SAFETY: the C library is loaded already, so no initialiser runs and no symbol arrives.
    let _ = unsafe { told!(lines, w, loader_calls::Open, open(c"libc.so.6", LoadFlags::standard())) };
    // SAFETY: no directory holds the second member, so the set fails; the first is loaded already.
    let _ = unsafe { told!(lines, w, loader_calls::OpenSet, open_set(&[c"libc.so.6", c"libworldports-told-none.so.9"], LoadFlags::standard())) };
    Ok(lines.text())
}
