//! The typed-call frame: each typed call of `LibcOs` between its kernel's `enter` and `leave`.

use std::io;

use worldports::HandBackError;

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
/// `$body` is evaluated as a closure (`kernel::answer_of`): a `?` or a `return` in it is its answer.
///
/// - `typed!(os, Marker, ("{detail}"), body)`: a call answering `io::Result`, whose refusal is
///   the kernel's error;
/// - `typed!(@given os, Marker, back, ...)`: a call answering `HandBackError`, whose refusal gives
///   `back` back;
/// - `typed!(@sure os, Marker, ...)`: a call that cannot fail on Linux, whose refusal is a bug of
///   the kernel's implementation, and panics (`kernel::enter_sure`).
macro_rules! typed {
    ($os:expr, $marker:ident, ($($detail:tt)*), $body:expr) => {
        typed!(@made $os, $marker, |e| return Err(e), ($($detail)*), $body)
    };
    (@given $os:expr, $marker:ident, $back:expr, ($($detail:tt)*), $body:expr) => {
        typed!(@made $os, $marker, |e| return Err(HandBackError { error: e, value: $back }), ($($detail)*), $body)
    };
    (@sure $os:expr, $marker:ident, ($($detail:tt)*), $body:expr) => {{
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, $($detail)*);
        let info = TypedCall::system::<os_calls::$marker>(&detail);
        $crate::kernel::enter_sure(&$os.kernel, &info);
        let entered = $crate::kernel::Entered::new(&$os.kernel, &info);
        let answer = $crate::kernel::answer_of(|| $body);
        entered.leave(Ok(()));
        answer
    }};
    (@made $os:expr, $marker:ident, |$e:ident| $refuse:expr, ($($detail:tt)*), $body:expr) => {{
        let detail = |f: &mut fmt::Formatter<'_>| write!(f, $($detail)*);
        let info = TypedCall::system::<os_calls::$marker>(&detail);
        match $os.kernel.enter(&info) {
            Ok(()) => {}
            Err($e) => $refuse,
        }
        let entered = $crate::kernel::Entered::new(&$os.kernel, &info);
        let answer = $crate::kernel::answer_of(|| $body);
        entered.leave(Outcome::outcome(&answer));
        answer
    }};
}

#[cfg(test)]
mod tests {
    use core::fmt;
    use std::{
        io,
        panic::{AssertUnwindSafe, catch_unwind},
        sync::{Arc, Mutex},
    };

    use worldports::{HandBackError, Reach, os_calls};

    use super::Outcome;
    use crate::{Kernel, RawCall, SiteObserver, TypedCall, kernel::Entered};

    /// Hears how each call starts and ends.
    #[derive(Clone, Default)]
    struct Heard(Arc<Mutex<Vec<String>>>);
    impl Heard {
        fn hear(&self, what: String) {
            self.0.lock().expect("never poisoned").push(what);
        }
        fn taken(&self) -> Vec<String> {
            self.0.lock().expect("never poisoned").drain(..).collect()
        }
    }
    impl SiteObserver for Heard {}
    // SAFETY: it makes no call.
    unsafe impl Kernel for Heard {
        const REACH: Reach = Reach::REAL;
        fn admits_real(&self, _: RawCall) -> bool {
            false
        }
        fn enter(&self, call: &TypedCall<'_>) -> io::Result<()> {
            self.hear(format!("enter {}", call.entry()));
            Ok(())
        }
        fn leave(&self, call: &TypedCall<'_>, outcome: Result<(), &io::Error>) {
            self.hear(format!("leave {} {:?}", call.entry(), outcome.map_err(io::Error::raw_os_error)));
        }
        fn leave_unwound(&self, call: &TypedCall<'_>) {
            self.hear(format!("unwound {}", call.entry()));
        }
    }

    /// What `typed!` asks of the part it is written in.
    #[derive(Default)]
    struct Part {
        kernel: Heard,
    }

    fn refusal() -> io::Error {
        io::Error::from_raw_os_error(libc::EINVAL)
    }

    /// Ends the function it is written in.
    macro_rules! give_up {
        () => {
            return Err(refusal())
        };
    }

    const FAILED: [&str; 2] = ["enter os.dup", "leave os.dup Err(Some(22))"];

    impl Part {
        fn asks(&self, inner: io::Result<u32>) -> io::Result<u32> {
            typed!(self, Dup, (""), Ok(inner? + 1))
        }
        fn returns(&self, stop: bool) -> io::Result<u32> {
            typed!(self, Dup, (""), {
                if stop {
                    return Err(refusal());
                }
                Ok(1)
            })
        }
        fn returns_in_a_macro(&self, stop: bool) -> io::Result<u32> {
            typed!(self, Dup, (""), {
                if stop {
                    give_up!();
                }
                Ok(1)
            })
        }
        fn asks_after_literals(&self, inner: io::Result<u32>) -> io::Result<usize> {
            typed!(self, Dup, ("{}", ')'), {
                let quote = '"';
                /* ) */
                let raw = r#"")"#;
                Ok(inner? as usize + raw.len() + quote.len_utf8())
            })
        }
        fn asks_in_braces(&self, inner: io::Result<u32>) -> io::Result<u32> {
            typed! { self, Dup, (""), Ok(inner? + 1) }
        }
        fn asks_in_a_loop(&self, inner: &[io::Result<u32>]) -> io::Result<u32> {
            typed!(self, Dup, (""), {
                let mut sum = 0;
                for each in inner {
                    match each {
                        Ok(0) => continue,
                        Ok(n) => sum += n,
                        Err(_) => break,
                    }
                }
                if sum == 0 { Err(refusal()) } else { Ok(sum) }
            })
        }
        fn hands_back(&self, stop: bool, back: u32) -> Result<(), HandBackError<u32>> {
            typed!(@given self, Dup, back, (""), {
                if stop {
                    return Err(HandBackError { error: refusal(), value: back });
                }
                Ok(())
            })
        }
        fn cannot_fail(&self, inner: Option<u32>) -> Option<u32> {
            typed!(@sure self, Dup, (""), Some(inner? + 1))
        }
    }

    #[test]
    fn a_body_that_ends_early_is_left_with_its_answer_and_not_as_a_panic() {
        let part = Part::default();
        let heard = |answered: bool| {
            assert!(answered, "the early answer is the call's");
            part.kernel.taken()
        };
        assert_eq!(heard(part.asks(Err(refusal())).is_err()), FAILED);
        assert_eq!(heard(part.returns(true).is_err()), FAILED);
        assert_eq!(heard(part.returns_in_a_macro(true).is_err()), FAILED);
        assert_eq!(heard(part.asks_after_literals(Err(refusal())).is_err()), FAILED);
        assert_eq!(heard(part.asks_in_braces(Err(refusal())).is_err()), FAILED);
        assert_eq!(heard(part.asks_in_a_loop(&[Ok(0), Err(refusal()), Ok(1)]).is_err()), FAILED);
        assert_eq!(heard(part.hands_back(true, 7).is_err_and(|e| e.value == 7)), FAILED);
        assert_eq!(heard(part.cannot_fail(None).is_none()), ["enter os.dup", "leave os.dup Ok(())"]);
    }

    #[test]
    fn a_body_that_runs_to_its_end_is_left_with_its_answer() {
        let part = Part::default();
        assert_eq!(part.asks(Ok(1)).ok(), Some(2));
        assert_eq!(part.returns(false).ok(), Some(1));
        assert_eq!(part.asks_in_a_loop(&[Ok(0), Ok(2), Ok(3)]).ok(), Some(5));
        assert_eq!(part.cannot_fail(Some(1)), Some(2));
        assert_eq!(part.kernel.taken().iter().filter(|heard| *heard == "leave os.dup Ok(())").count(), 4);
    }

    /// The second line behind the closure: a call that is entered and dropped with no `leave`,
    /// on a thread that is not unwinding, was left early by a bug of this crate.
    #[test]
    #[cfg(debug_assertions)]
    fn an_entered_call_dropped_without_a_panic_is_refused_and_still_told() {
        let kernel = Heard::default();
        let detail = |_: &mut fmt::Formatter<'_>| Ok(());
        let call = TypedCall::system::<os_calls::Dup>(&detail);
        let dropped = catch_unwind(AssertUnwindSafe(|| drop(Entered::new(&kernel, &call))));
        let message = dropped.expect_err("an early exit is a bug").downcast::<String>().expect("a formatted message");
        assert_eq!(*message, "`os.dup` left its body before its kernel's `leave`");
        assert_eq!(kernel.taken(), ["unwound os.dup"]);
    }
}
