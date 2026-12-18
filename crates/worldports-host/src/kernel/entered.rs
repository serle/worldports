//! The guards of a typed call between the kernel's `enter` and `leave`, and of a release.

use std::{io, mem, thread};

use crate::{Kernel, TypedCall};

/// A typed call the kernel has entered: it is left once, with its outcome, or told to the kernel
/// as unwound if its body panics first.
///
/// Dropping it on a thread that is not unwinding is a bug of this crate, a call left before its
/// `leave`, and a debug build panics there after telling the kernel.
pub(crate) struct Entered<'a, 'c, K: Kernel> {
    kernel: &'a K,
    call: &'a TypedCall<'c>,
}

impl<'a, 'c, K: Kernel> Entered<'a, 'c, K> {
    /// Returns the guard of `call`, which `kernel`'s `enter` has just let through.
    #[inline(always)]
    pub(crate) const fn new(kernel: &'a K, call: &'a TypedCall<'c>) -> Self {
        Self { kernel, call }
    }

    /// Tells the kernel the call ended with `outcome`.
    #[inline(always)]
    #[track_caller]
    pub(crate) fn leave(self, outcome: Result<(), &io::Error>) {
        let (kernel, call) = (self.kernel, self.call);
        mem::forget(self);
        kernel.leave(call, outcome);
    }
}

impl<K: Kernel> Drop for Entered<'_, '_, K> {
    #[inline(always)]
    fn drop(&mut self) {
        // Asked in a debug build only: otherwise every call over a kernel that hears nothing
        // would keep a landing pad for this question alone.
        let early = cfg!(debug_assertions) && !thread::panicking();
        self.kernel.leave_unwound(self.call);
        assert!(!early, "`{}` left its body before its kernel's `leave`", self.call.entry());
    }
}

/// Returns the answer of `body`, a typed call's, made between `Entered::new` and `leave`. The body is a closure so that nothing in it can
/// pass the kernel's `leave`: a `?` or a `return` ends the body with its answer, and a `break` or
/// a `continue` to a loop around the call does not compile.
#[inline(always)]
pub(crate) fn answer_of<T>(body: impl FnOnce() -> T) -> T {
    body()
}

/// A release that is made and left when dropped: after the kernel's `enter`, and also when that
/// `enter` panics, so that what a drop gives up goes back through its kernel either way.
pub(crate) struct Release<'a, 'c, K: Kernel, F: FnOnce() -> io::Result<()>> {
    kernel: &'a K,
    call: &'a TypedCall<'c>,
    body: Option<F>,
}

impl<'a, 'c, K: Kernel, F: FnOnce() -> io::Result<()>> Release<'a, 'c, K, F> {
    /// Returns the release `call` of `kernel`, which `body` makes.
    #[inline(always)]
    pub(crate) const fn new(kernel: &'a K, call: &'a TypedCall<'c>, body: F) -> Self {
        Self { kernel, call, body: Some(body) }
    }
}

impl<K: Kernel, F: FnOnce() -> io::Result<()>> Drop for Release<'_, '_, K, F> {
    #[inline(always)]
    fn drop(&mut self) {
        if let Some(body) = self.body.take() {
            let entered = Entered::new(self.kernel, self.call);
            let answer = body();
            entered.leave(answer.as_ref().copied());
        }
    }
}
