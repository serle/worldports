//! `Parts`, a world composed from parts, and `parts!`, which fills every part not named with
//! `Host`'s.
//!
//! Design: .notes/design/WORLDPORTS.md §04

use super::{Env, Fs, StdEnv, StdFs, World};
use crate::{Clock, ClockSpawn, SystemClock};

/// A world composed from parts: one field per part, each named as its accessor.
///
/// Write it with [`parts!`](crate::parts), which takes only the parts a test replaces and fills
/// the rest with [`Host`](struct@crate::Host)'s:
///
/// ```
/// use worldports::{Clock, ManualClock, World, parts};
///
/// let clock = ManualClock::at("2026-12-09T14:30:00Z");
/// let w = parts! { clock: clock.clone() }; // Host's files and environment, a hand-moved clock
/// assert_eq!(w.clock().now().to_string(), "2026-12-09T14:30:00Z");
/// ```
///
/// The fields are public, so the full literal is the same value:
/// `Parts { clock: clock.clone(), fs: StdFs, env: StdEnv }`. A full literal names every part, so
/// it changes each time a part is added to the world; `parts!` names only the parts replaced.
///
/// Each type parameter must be the part it names, so a value that is not one is refused where
/// it is written:
///
/// ```compile_fail,E0277
/// use worldports::parts;
///
/// let w = parts! { env: 42 };
/// // error[E0277]: `{integer}` is not an environment part: it does not implement `Env`
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Parts<C: Clock + ClockSpawn = SystemClock, F: Fs = StdFs, E: Env = StdEnv> {
    /// The clock: [`World::clock`] returns a clone of it.
    pub clock: C,
    /// The files: [`World::fs`] lends it.
    pub fs: F,
    /// The environment: [`World::env`] lends it.
    pub env: E,
}

const _: () = assert!(size_of::<Parts>() == 0, "`Parts::host()` is zero-sized");

impl Parts {
    /// Returns [`Host`](struct@crate::Host)'s parts, each in its field: what `parts! {}` writes.
    #[inline]
    #[must_use]
    pub const fn host() -> Self {
        Self {
            clock: SystemClock,
            fs: StdFs,
            env: StdEnv,
        }
    }
}

impl<C, F, E> World for Parts<C, F, E>
where
    C: Clock + ClockSpawn,
    F: Fs + 'static,
    E: Env + 'static,
{
    type Clock = C;
    type Fs = F;
    type Env = E;

    #[inline]
    fn clock(&self) -> C {
        self.clock.clone()
    }

    #[inline]
    fn fs(&self) -> &F {
        &self.fs
    }

    #[inline]
    fn env(&self) -> &E {
        &self.env
    }
}

/// Composes a world from the parts named, filling every other part with [`Host`](struct@crate::Host)'s.
///
/// The block is `key: value` pairs, separated by commas, each key at most once, in any order.
/// The keys are the parts' accessors:
///
/// | Key | Value | When left out |
/// |---|---|---|
/// | `clock` | a [`Clock`] that is also a [`ClockSpawn`] | [`SystemClock`] |
/// | `fs` | an [`Fs`] | [`StdFs`] |
/// | `env` | an [`Env`] | [`StdEnv`] |
///
/// It writes the [`Parts`] literal with every field filled, the clock evaluated first.
/// `parts! {}` is [`Parts::host()`]. The cost is that of the literal: a field read per accessor.
///
/// ```
/// use std::{ffi::OsString, time::Duration};
///
/// use worldports::{Clock, Env, ManualClock, World, parts};
///
/// /// The test's environment: one variable.
/// #[derive(Clone)]
/// struct FeedDir(String);
///
/// impl Env for FeedDir {
///     fn var(&self, key: &str) -> Option<String> {
///         (key == "SPX_FEED_DIR").then(|| self.0.clone())
///     }
///     fn var_os(&self, key: &str) -> Option<OsString> {
///         self.var(key).map(OsString::from)
///     }
///     fn vars(&self) -> Vec<(OsString, OsString)> {
///         vec![("SPX_FEED_DIR".into(), self.0.clone().into())]
///     }
/// }
///
/// let clock = ManualClock::at("2026-12-09T14:30:00Z");
/// let w = parts! { clock: clock.clone(), env: FeedDir("/srv/feeds".into()) };
///
/// clock.advance(Duration::from_secs(90));
/// assert_eq!(w.clock().now().to_string(), "2026-12-09T14:31:30Z");
/// assert_eq!(w.env().var("SPX_FEED_DIR").as_deref(), Some("/srv/feeds"));
/// ```
///
/// An unknown key or a repeated one is refused, naming it; the error points at the whole
/// invocation:
///
/// ```compile_fail
/// use worldports::{ManualClock, parts};
///
/// let w = parts! { clokc: ManualClock::at("2026-12-09T14:30:00Z") };
/// // error: no key `clokc` in parts!; the keys are clock, fs, env
/// ```
///
/// ```compile_fail
/// use worldports::{StdEnv, parts};
///
/// let w = parts! { env: StdEnv, env: StdEnv };
/// // error: the key `env` is given twice in parts!
/// ```
#[macro_export]
macro_rules! parts {
    // Done: every slot that is still empty takes `Host`'s part.
    (@slots [$($clock:expr)?] [$($fs:expr)?] [$($env:expr)?] ;) => {{
        let clock = $crate::parts!(@or [$($clock)?] $crate::SystemClock);
        $crate::Parts {
            clock,
            fs: $crate::parts!(@or [$($fs)?] $crate::StdFs),
            env: $crate::parts!(@or [$($env)?] $crate::StdEnv),
        }
    }};

    (@slots [] [$($fs:expr)?] [$($env:expr)?] ; clock : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$value] [$($fs)?] [$($env)?] ; $($($rest)*)?)
    };
    (@slots [$($clock:expr)?] [] [$($env:expr)?] ; fs : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$($clock)?] [$value] [$($env)?] ; $($($rest)*)?)
    };
    (@slots [$($clock:expr)?] [$($fs:expr)?] [] ; env : $value:expr $(, $($rest:tt)*)?) => {
        $crate::parts!(@slots [$($clock)?] [$($fs)?] [$value] ; $($($rest)*)?)
    };

    // A known key whose slot is already filled.
    (@slots [$($clock:expr)?] [$($fs:expr)?] [$($env:expr)?] ; $key:ident : $($rest:tt)*) => {
        $crate::parts!(@unknown_or_repeated $key)
    };
    (@slots $($rest:tt)*) => {
        ::core::compile_error!("parts! takes `key: value` pairs separated by commas; the keys are clock, fs, env")
    };

    (@unknown_or_repeated clock) => { ::core::compile_error!("the key `clock` is given twice in parts!") };
    (@unknown_or_repeated fs) => { ::core::compile_error!("the key `fs` is given twice in parts!") };
    (@unknown_or_repeated env) => { ::core::compile_error!("the key `env` is given twice in parts!") };
    (@unknown_or_repeated $key:ident) => {
        ::core::compile_error!(::core::concat!("no key `", ::core::stringify!($key), "` in parts!; the keys are clock, fs, env"))
    };

    (@or [$value:expr] $default:expr) => { $value };
    (@or [] $default:expr) => { $default };

    ($($body:tt)*) => { $crate::parts!(@slots [] [] [] ; $($body)*) };
}
