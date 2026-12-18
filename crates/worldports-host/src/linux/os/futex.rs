//! The futex calls with a bit mask: `FUTEX_WAIT_BITSET` and `FUTEX_WAKE_BITSET`.

use core::{ptr, sync::atomic::AtomicU32, time::Duration};
use std::io;

use super::check_long;

/// `futex(FUTEX_WAIT_BITSET)` on a shared word, as a waiter of the bits `mask`, until the
/// absolute `CLOCK_MONOTONIC` time `until` (`None`: no limit).
pub(crate) fn futex_wait_bitset(word: &AtomicU32, expected: u32, mask: u32, until: Option<&libc::timespec>) -> io::Result<()> {
    let tp = until.map_or(ptr::null(), ptr::from_ref);
    // SAFETY: `word` is a live, aligned `u32` for the call; `tp` is null or a live `timespec`; the
    // fifth argument (`uaddr2`) is not read by this operation. A shared (non-private) futex, so a
    // word in shared memory works, and the clock of `tp` is `CLOCK_MONOTONIC` (no
    // `FUTEX_CLOCK_REALTIME`).
    check_long(unsafe { libc::syscall(libc::SYS_futex, word.as_ptr(), libc::FUTEX_WAIT_BITSET, expected, tp, ptr::null::<u32>(), mask) }).map(drop)
}

/// The `CLOCK_MONOTONIC` time `left` from now, as `FUTEX_WAIT_BITSET`'s absolute timeout takes it.
pub(crate) fn monotonic_after(left: Duration) -> libc::timespec {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `clock_gettime` writes one `timespec` through its second argument.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &raw mut now) };
    let nanos = now.tv_nsec + libc::c_long::from(left.subsec_nanos().cast_signed());
    let secs = libc::time_t::try_from(left.as_secs()).unwrap_or(libc::time_t::MAX);
    libc::timespec {
        tv_sec: now.tv_sec.saturating_add(secs).saturating_add(nanos / 1_000_000_000),
        tv_nsec: nanos % 1_000_000_000,
    }
}

/// `futex(FUTEX_WAKE_BITSET)` of up to `n` waiters whose mask shares a bit with `mask`.
pub(crate) fn futex_wake_bitset(word: &AtomicU32, n: u32, mask: u32) -> u32 {
    let n = i32::try_from(n).unwrap_or(i32::MAX);
    // SAFETY: `word` is a live, aligned `u32`; the timeout and `uaddr2` arguments are not read by
    // this operation.
    let r = unsafe { libc::syscall(libc::SYS_futex, word.as_ptr(), libc::FUTEX_WAKE_BITSET, n, ptr::null::<libc::timespec>(), ptr::null::<u32>(), mask) };
    u32::try_from(r).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::AtomicU32;
    use std::{sync::Arc, thread, time::Duration};

    use super::{futex_wait_bitset, futex_wake_bitset};

    /// A wake whose mask shares no bit with the waiter's wakes nobody; one that shares a bit
    /// wakes it.
    #[test]
    fn a_wake_reaches_only_a_waiter_whose_mask_it_shares() {
        let word = Arc::new(AtomicU32::new(0));
        let theirs = Arc::clone(&word);
        let waiter = thread::spawn(move || futex_wait_bitset(&theirs, 0, 0b01, None));
        let mut woken = 0;
        while woken == 0 {
            assert_eq!(futex_wake_bitset(&word, 1, 0b10), 0, "a wake of another bit");
            woken = futex_wake_bitset(&word, 1, 0b11);
            if woken == 0 {
                thread::sleep(Duration::from_millis(1));
            }
        }
        assert_eq!(woken, 1);
        assert!(waiter.join().expect("the waiter").is_ok());
    }
}
