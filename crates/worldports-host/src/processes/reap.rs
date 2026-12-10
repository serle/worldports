//! A child's reap word: running, reaping, reaped. One waiter at a time calls `waitid`, and every
//! waiter learns the status it got. Written over a word and a futex, so the loom models run it
//! over an emulated one.

use core::sync::atomic::Ordering::{Acquire, Relaxed, Release};

use worldports::{ExitStatus, Signal};

use crate::threads::word::{Futex, Word32};

/// Nobody is reaping, and no status is kept.
pub(crate) const RUNNING: u32 = 0;
/// One waiter is asking the kernel; the others wait on the word.
pub(crate) const REAPING: u32 = 1;
/// The status is kept in the status word, for every later call.
pub(crate) const REAPED: u32 = 2;

/// What a waiter finds on the word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Claim {
    /// The child was reaped: its status.
    Reaped(ExitStatus),
    /// Another waiter is reaping it.
    Busy,
    /// This waiter took the word, and alone asks the kernel.
    Won,
}

/// A status as the status word holds it: the kind in the second byte, the code or signal in the
/// first.
const fn encode(status: ExitStatus) -> u32 {
    match status {
        ExitStatus::Exited(code) => 0x100 | code as u32,
        ExitStatus::Signalled(signal) => 0x200 | (signal.raw().cast_unsigned() & 0xff),
    }
}

/// The status the status word holds.
const fn decode(word: u32) -> ExitStatus {
    let low = (word & 0xff) as u8;
    if word & 0x200 == 0 {
        ExitStatus::Exited(low)
    } else {
        ExitStatus::Signalled(Signal::from_raw(low as i32))
    }
}

/// Takes the word if nobody is reaping, or reads the status a reaper kept. A reader that loads
/// `REAPED` (`Acquire`) reads the status the reaper stored before it (`Release`).
pub(crate) fn claim(state: &impl Word32, status: &impl Word32) -> Claim {
    let mut seen = state.load(Acquire);
    loop {
        match seen {
            REAPED => return Claim::Reaped(decode(status.load(Relaxed))),
            REAPING => return Claim::Busy,
            _ => match state.compare_exchange(RUNNING, REAPING, Acquire, Acquire) {
                Ok(_) => return Claim::Won,
                Err(now) => seen = now,
            },
        }
    }
}

/// As the waiter that won the word: keeps the status the kernel answered and marks the child
/// reaped, or gives the word back to running when the kernel answered "not yet" or an error,
/// then wakes every waiter on the word. A waiter woken to running contends again.
pub(crate) fn settle<F: Futex>(f: &F, state: &F::Word, status: &F::Word, found: Option<ExitStatus>) {
    match found {
        Some(s) => {
            status.swap(encode(s), Relaxed);
            state.swap(REAPED, Release);
        }
        None => {
            state.swap(RUNNING, Release);
        }
    }
    f.wake(state, u32::MAX);
}

/// Sleeps on the word while another waiter reaps, until it changes or the futex's deadline:
/// `false` when the deadline passed.
pub(crate) fn sleep_while_reaping<F: Futex>(f: &F, state: &F::Word) -> bool {
    f.wait(state, REAPING)
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

    use worldports::{ExitStatus, Signal};

    use super::{Claim, REAPING, claim, decode, encode, settle};
    use crate::threads::Wake;

    #[test]
    fn statuses_round_trip_through_the_word() {
        for s in [
            ExitStatus::Exited(0),
            ExitStatus::Exited(255),
            ExitStatus::Signalled(Signal::KILL),
            ExitStatus::Signalled(Signal::from_raw(64)),
        ] {
            assert_eq!(decode(encode(s)), s);
        }
    }

    #[test]
    fn a_second_claim_waits_and_then_reads_the_kept_status() {
        let (state, status) = (AtomicU32::new(0), AtomicU32::new(0));
        assert_eq!(claim(&state, &status), Claim::Won);
        assert_eq!(claim(&state, &status), Claim::Busy);
        assert_eq!(state.load(Relaxed), REAPING);
        settle(&Wake, &state, &status, Some(ExitStatus::Exited(3)));
        assert_eq!(claim(&state, &status), Claim::Reaped(ExitStatus::Exited(3)));
    }

    #[test]
    fn a_not_yet_gives_the_word_back() {
        let (state, status) = (AtomicU32::new(0), AtomicU32::new(0));
        assert_eq!(claim(&state, &status), Claim::Won);
        settle(&Wake, &state, &status, None);
        assert_eq!(claim(&state, &status), Claim::Won);
    }
}
