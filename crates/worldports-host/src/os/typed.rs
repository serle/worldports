//! The typed-call frame: each typed call of `LibcOs` between its kernel's `enter` and `leave`.

use std::io;

use worldports::HandBackError;

/// The value of `$answer`, or its error as the answer of the block labelled `$call`: `?` for a
/// typed call's body, which must reach the kernel's `leave`.
macro_rules! ok {
    ($call:lifetime, $answer:expr) => {
        match $answer {
            Ok(v) => v,
            Err(e) => break $call Err(e),
        }
    };
}

/// How a typed call ended, as [`Kernel::leave`] is told.
pub(super) trait Outcome {
    /// `Ok`, or the call's error.
    fn outcome(&self) -> Result<(), &io::Error>;
}
impl<T> Outcome for io::Result<T> {
    #[inline(always)]
    fn outcome(&self) -> Result<(), &io::Error> {
        self.as_ref().map(drop)
    }
}
impl<T, R> Outcome for Result<T, HandBackError<R>> {
    #[inline(always)]
    fn outcome(&self) -> Result<(), &io::Error> {
        self.as_ref().map(drop).map_err(|refused| &refused.error)
    }
}

/// Makes typed call `$marker` of `$os`: tells its kernel it starts (`enter`), evaluates `$body`,
/// tells the kernel how it ended (`leave`). The detail is written only when the kernel asks.
///
/// - `typed!(os, Marker, ("{detail}"), body)`: a call answering `io::Result`, whose refusal is
///   the kernel's error;
/// - `typed!(@given os, Marker, back, ...)`: a call answering `HandBackError`, whose refusal gives
///   `back` back;
/// - `typed!(@sure os, Marker, ...)`: a call that cannot fail on Linux, whose refusal is a bug of
///   the kernel's implementation, and panics.
macro_rules! typed {
    ($os:expr, $marker:ident, ($($detail:tt)*), $body:expr) => {
        typed!(@made $os, $marker, |e| return Err(e), ($($detail)*), $body)
    };
    (@given $os:expr, $marker:ident, $back:expr, ($($detail:tt)*), $body:expr) => {
        typed!(@made $os, $marker, |e| return Err(HandBackError { error: e, value: $back }), ($($detail)*), $body)
    };
    (@sure $os:expr, $marker:ident, ($($detail:tt)*), $body:expr) => {{
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, $($detail)*);
        let info = TypedCall::new(<os_calls::$marker as Call>::ENTRY, &detail);
        if let Err(e) = $os.kernel.enter(&info) {
            panic!("`{}` cannot fail, and the kernel refused it: {e}", info.entry());
        }
        let answer = $body;
        $os.kernel.leave(&info, Ok(()));
        answer
    }};
    (@made $os:expr, $marker:ident, |$e:ident| $refuse:expr, ($($detail:tt)*), $body:expr) => {{
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, $($detail)*);
        let info = TypedCall::new(<os_calls::$marker as Call>::ENTRY, &detail);
        match $os.kernel.enter(&info) {
            Ok(()) => {}
            Err($e) => $refuse,
        }
        let answer = $body;
        $os.kernel.leave(&info, Outcome::outcome(&answer));
        answer
    }};
}
