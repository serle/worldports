//! `Host`'s environment, `StdEnv`: `std::env` over a `Kernel`.

use core::{fmt, ptr};
use std::{env, ffi::OsString, io, path::PathBuf};

use crate::{
    Kernel, Linux, TypedCall,
    kernel::{Entered, RawCall, refused, sure_real},
};
use worldports::{Env, SystemCall, env_calls};

/// [`Host`](struct@crate::Host)'s environment: `std::env`, each call told to its kernel. Zero-sized
/// over [`Linux`].
///
/// No call of `std::env` is a `Kernel` method: a kernel admits or refuses them all as
/// [`RawCall::StdEnv`], and a simulator answers them in an environment part of its own.
///
/// ```
/// use worldports::prelude::*;
/// use worldports_host::StdEnv;
///
/// assert!(StdEnv.temp_dir().is_absolute());
/// ```
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct StdEnv<K: Kernel = Linux> {
    kernel: K,
}

/// [`StdEnv`](struct@StdEnv) over [`Linux`], as a value: `env: StdEnv`.
#[expect(non_upper_case_globals, reason = "the value reads as the type it is: `env: StdEnv`")]
pub const StdEnv: StdEnv = StdEnv { kernel: Linux };

const _: () = assert!(size_of::<StdEnv>() == 0, "`StdEnv` is zero-sized over Linux");

impl<K: Kernel> StdEnv<K> {
    /// Returns the environment over `kernel`.
    #[inline]
    #[must_use]
    pub const fn with_kernel(kernel: K) -> Self {
        Self { kernel }
    }

    /// Returns the kernel this part calls.
    #[inline]
    #[must_use]
    pub const fn kernel(&self) -> &K {
        &self.kernel
    }

    /// Lends `kernel` as the environment over it, for as long as the kernel lives.
    #[inline]
    pub(crate) const fn lend(kernel: &K) -> &Self {
        // SAFETY: `StdEnv<K>` is `#[repr(transparent)]` over its one field, a `K`, so a valid,
        // aligned reference to a `K` is one to a `StdEnv<K>`, for the same lifetime.
        unsafe { &*ptr::from_ref(kernel).cast::<Self>() }
    }

    /// Makes the typed call `C`, which cannot fail, around `std::env`'s `body`.
    ///
    /// # Panics
    ///
    /// When the kernel refuses the call, or does not admit [`RawCall::StdEnv`].
    #[inline]
    #[track_caller]
    fn read<C: SystemCall, T>(&self, detail: &dyn Fn(&mut fmt::Formatter<'_>) -> fmt::Result, body: impl FnOnce() -> T) -> T {
        sure_real::<K, C, T>(&self.kernel, RawCall::StdEnv, detail, body)
    }
}

impl<K: Kernel> fmt::Debug for StdEnv<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StdEnv")
    }
}

impl<K: Kernel> Env for StdEnv<K> {
    #[inline]
    #[track_caller]
    fn args_os(&self) -> Vec<OsString> {
        self.read::<env_calls::ArgsOs, _>(&|_| Ok(()), || env::args_os().collect())
    }

    #[inline]
    #[track_caller]
    fn var(&self, key: &str) -> Option<String> {
        self.read::<env_calls::Var, _>(&|f| write!(f, "{key:?}"), || env::var(key).ok())
    }

    #[inline]
    #[track_caller]
    fn var_os(&self, key: &str) -> Option<OsString> {
        self.read::<env_calls::VarOs, _>(&|f| write!(f, "{key:?}"), || env::var_os(key))
    }

    #[inline]
    #[track_caller]
    fn vars(&self) -> Vec<(OsString, OsString)> {
        self.read::<env_calls::Vars, _>(&|_| Ok(()), || env::vars_os().collect())
    }

    #[inline]
    #[track_caller]
    fn temp_dir(&self) -> PathBuf {
        self.read::<env_calls::TempDir, _>(&|_| Ok(()), env::temp_dir)
    }

    #[inline]
    #[track_caller]
    fn current_dir(&self) -> io::Result<PathBuf> {
        let call = TypedCall::system::<env_calls::CurrentDir>(&|_| Ok(()));
        self.kernel.enter(&call)?;
        let entered = Entered::new(&self.kernel, &call);
        let answer = if self.kernel.admits_real(RawCall::StdEnv) {
            env::current_dir()
        } else {
            Err(refused(RawCall::StdEnv))
        };
        entered.leave(answer.as_ref().map(drop));
        answer
    }
}
