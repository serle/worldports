//! The processor's cycle counter: the bare reads, and the rate discovered once per process.
//!
//! Discovery reads the machine's facts outside any `Kernel`: a clock holds no kernel, so a test
//! that wants other answers replaces the clock.

#[cfg(target_arch = "x86_64")]
use core::time::Duration;
use std::sync::OnceLock;
#[cfg(target_arch = "x86_64")]
use std::{fs, thread};

use worldports::{TickRate, TickRateError, Ticks};

/// Reads the counter, unordered.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
pub(super) fn ticks() -> Ticks {
    Ticks::from_raw(rdtsc())
}

/// Reads the counter after every earlier instruction has finished: `lfence; rdtsc`, which costs
/// less than `rdtscp` and needs no processor number, the counter being invariant across cores.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
pub(super) fn ticks_ordered() -> Ticks {
    // SAFETY: SSE2 is part of the x86-64 baseline, so `lfence` exists on every processor this
    // target runs on; it orders instructions and touches no memory.
    unsafe { core::arch::x86_64::_mm_lfence() };
    Ticks::from_raw(rdtsc())
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn rdtsc() -> u64 {
    // SAFETY: `rdtsc` reads a register and writes no memory. A thread whose counter is disabled
    // (`PR_SET_TSC`) faults here; the contract asks a program to read the counter only after
    // `tick_rate` answered `Ok` on the same thread, which checks that setting.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// Reads the virtual counter, unordered.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub(super) fn ticks() -> Ticks {
    let n: u64;
    // SAFETY: reads a system register EL0 may read; no memory is touched.
    unsafe { core::arch::asm!("mrs {n}, cntvct_el0", n = out(reg) n, options(nomem, nostack, preserves_flags)) };
    Ticks::from_raw(n)
}

/// Reads the virtual counter after an instruction barrier.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub(super) fn ticks_ordered() -> Ticks {
    let n: u64;
    // SAFETY: `isb` orders the read after earlier instructions, and without `nomem` the compiler
    // keeps memory operations on their side of it; the read touches no memory.
    unsafe { core::arch::asm!("isb", "mrs {n}, cntvct_el0", n = out(reg) n, options(nostack, preserves_flags)) };
    Ticks::from_raw(n)
}

/// Answers the rate, or why there is none: the machine's facts from the first call, then this
/// thread's `PR_GET_TSC`, read on every call because the setting is per thread.
pub(super) fn tick_rate() -> Result<TickRate, TickRateError> {
    static MACHINE: OnceLock<Result<TickRate, TickRateError>> = OnceLock::new();
    if counter_disabled() {
        return Err(TickRateError::CounterDisabled);
    }
    MACHINE.get_or_init(discover).clone()
}

#[cfg(target_arch = "x86_64")]
fn counter_disabled() -> bool {
    let mut mode: libc::c_int = 0;
    // SAFETY: `PR_GET_TSC` writes one `int` through its second argument, which points at `mode`.
    let r = unsafe { libc::prctl(libc::PR_GET_TSC, &raw mut mode) };
    r == 0 && mode == libc::PR_TSC_SIGSEGV
}

#[cfg(target_arch = "aarch64")]
fn counter_disabled() -> bool {
    false
}

#[cfg(target_arch = "x86_64")]
fn discover() -> Result<TickRate, TickRateError> {
    // CPUID 0x80000007, EDX bit 8: the invariant counter (`constant_tsc` and `nonstop_tsc`).
    let max = core::arch::x86_64::__cpuid(0x8000_0000).eax;
    if max < 0x8000_0007 || core::arch::x86_64::__cpuid(0x8000_0007).edx & (1 << 8) == 0 {
        return Err(TickRateError::NotInvariant);
    }
    let source = fs::read_to_string("/sys/devices/system/clocksource/clocksource0/current_clocksource").map_err(|_| TickRateError::RateUnavailable)?;
    let source = source.trim();
    if source != "tsc" {
        return Err(TickRateError::ClocksourceNotTsc(source.to_owned()));
    }
    perf::rate().map_or_else(paired, Ok)
}

#[cfg(target_arch = "aarch64")]
fn discover() -> Result<TickRate, TickRateError> {
    let hz: u64;
    // SAFETY: reads a system register EL0 may read; no memory is touched.
    unsafe { core::arch::asm!("mrs {hz}, cntfrq_el0", hz = out(reg) hz, options(nomem, nostack, preserves_flags)) };
    if hz == 0 {
        return Err(TickRateError::RateUnavailable);
    }
    Ok(fixed_point(1_000_000_000, u128::from(hz)))
}

/// The widest rate `ns = ticks × mult >> shift` for `ns` nanoseconds per `ticks` ticks whose
/// `mult` fits a `u32`.
fn fixed_point(ns: u128, ticks: u128) -> TickRate {
    let mut shift = 32;
    loop {
        let mult = (ns << shift) / ticks.max(1);
        if let Ok(m) = u32::try_from(mult) {
            return TickRate::from_parts(m, shift);
        }
        if shift == 0 {
            return TickRate::from_parts(u32::MAX, 0);
        }
        shift -= 1;
    }
}

/// The longest a bracketed read may span, in ticks, before it is retried.
#[cfg(target_arch = "x86_64")]
const BRACKET: u64 = 400;
/// The most retries one end of the window makes before the rate is unavailable.
#[cfg(target_arch = "x86_64")]
const RETRIES: u32 = 1_000;
/// The window between the two bracketed reads.
#[cfg(target_arch = "x86_64")]
const WINDOW: Duration = Duration::from_millis(10);

/// The rate from two bracketed reads of the counter against `CLOCK_MONOTONIC_RAW`, the kernel's
/// own conversion of the counter with no NTP correction, a window apart.
#[cfg(target_arch = "x86_64")]
fn paired() -> Result<TickRate, TickRateError> {
    let first = bracketed().ok_or(TickRateError::RateUnavailable)?;
    thread::sleep(WINDOW);
    let second = bracketed().ok_or(TickRateError::RateUnavailable)?;
    let ticks = second.0.checked_sub(first.0).filter(|t| *t > 0).ok_or(TickRateError::RateUnavailable)?;
    let ns = second.1.checked_sub(first.1).filter(|n| *n > 0).ok_or(TickRateError::RateUnavailable)?;
    Ok(fixed_point(ns, ticks))
}

/// One read of the raw monotonic clock between two counter reads at most [`BRACKET`] apart, as
/// `(twice the counter's midpoint, twice the nanoseconds)`, so the midpoint keeps its half tick.
#[cfg(target_arch = "x86_64")]
fn bracketed() -> Option<(u128, u128)> {
    for _ in 0..RETRIES {
        let before = rdtsc();
        let ns = raw_monotonic()?;
        let after = rdtsc();
        if after >= before && after - before <= BRACKET {
            return Some((u128::from(before) + u128::from(after), 2 * ns));
        }
    }
    None
}

#[cfg(target_arch = "x86_64")]
fn raw_monotonic() -> Option<u128> {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `clock_gettime` writes one `timespec` through its second argument.
    let r = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC_RAW, &raw mut ts) };
    if r != 0 {
        return None;
    }
    Some(u128::try_from(ts.tv_sec).ok()? * 1_000_000_000 + u128::try_from(ts.tv_nsec).ok()?)
}

/// The rate the perf mmap page states: the scheduler clock's conversion of the counter, derived
/// from the kernel's own measure of the counter's frequency.
#[cfg(target_arch = "x86_64")]
mod perf {
    use core::{ffi::c_void, mem, ptr, sync::atomic};

    use worldports::TickRate;

    /// `perf_event_attr` as far as `PERF_ATTR_SIZE_VER0`: the fields a self-monitoring software
    /// event needs.
    #[repr(C)]
    struct Attr {
        kind: u32,
        size: u32,
        config: u64,
        sample: u64,
        sample_type: u64,
        read_format: u64,
        flags: u64,
        wakeup: u32,
        bp_type: u32,
        config1: u64,
    }

    const PERF_TYPE_SOFTWARE: u32 = 1;
    const PERF_FLAG_FD_CLOEXEC: libc::c_ulong = 1 << 3;
    const PERF_COUNT_SW_DUMMY: u64 = 9;
    /// `exclude_kernel` and `exclude_hv`: a user-space-only event, the least privilege asked.
    const EXCLUDE: u64 = (1 << 5) | (1 << 6);
    /// The head of `perf_event_mmap_page`, up to the conversion's two fields.
    #[repr(C)]
    struct Page {
        version: u32,
        compat_version: u32,
        /// The sequence word the kernel bumps around an update.
        lock: u32,
        index: u32,
        offset: i64,
        time_enabled: u64,
        time_running: u64,
        capabilities: u64,
        pmc_width: u16,
        time_shift: u16,
        time_mult: u32,
    }
    /// `cap_user_time`: the page's `time_*` fields convert the counter.
    const CAP_USER_TIME: u64 = 1 << 3;

    /// Answers the page's rate, or `None` when the process may not open the event (a
    /// `perf_event_paranoid` above 2 refuses it) or the page states no conversion.
    pub(super) fn rate() -> Option<TickRate> {
        let mut attr = Attr {
            kind: PERF_TYPE_SOFTWARE,
            size: u32::try_from(size_of::<Attr>()).ok()?,
            config: PERF_COUNT_SW_DUMMY,
            sample: 0,
            sample_type: 0,
            read_format: 0,
            flags: EXCLUDE,
            wakeup: 0,
            bp_type: 0,
            config1: 0,
        };
        // SAFETY: `perf_event_open` reads `attr`, which lives across the call and states its own
        // size; it keeps no pointer to it. Pid 0 and cpu -1 name this thread on any CPU.
        let fd = unsafe { libc::syscall(libc::SYS_perf_event_open, &raw mut attr, 0, -1, -1, PERF_FLAG_FD_CLOEXEC) };
        let fd = i32::try_from(fd).ok().filter(|fd| *fd >= 0)?;
        let page = page_size();
        // SAFETY: maps one page of the event's descriptor read-only; the mapping is new and is
        // unmapped below before anything else can see it.
        let at = unsafe { libc::mmap(ptr::null_mut(), page, libc::PROT_READ, libc::MAP_SHARED, fd, 0) };
        let rate = if at == libc::MAP_FAILED { None } else { read(at.cast_const(), page) };
        // SAFETY: `fd` is the descriptor opened above, closed once.
        unsafe { libc::close(fd) };
        rate
    }

    fn page_size() -> usize {
        // SAFETY: `sysconf` reads a value; no pointer is passed.
        usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(4096)
    }

    /// Reads the conversion from the page at `at` under its sequence word, then unmaps it.
    fn read(at: *const c_void, page: usize) -> Option<TickRate> {
        let head = at.cast::<Page>();
        let lock = head.wrapping_byte_add(mem::offset_of!(Page, lock)).cast::<u32>();
        let caps = head.wrapping_byte_add(mem::offset_of!(Page, capabilities)).cast::<u64>();
        let shift = head.wrapping_byte_add(mem::offset_of!(Page, time_shift)).cast::<u16>();
        let mult = head.wrapping_byte_add(mem::offset_of!(Page, time_mult)).cast::<u32>();
        let mut rate = None;
        for _ in 0..1_000 {
            // SAFETY: each field lies inside the mapped page, which is page-aligned, so each is
            // aligned as its `Page` field is; the kernel writes them, so they are read volatile.
            let seq = unsafe { lock.read_volatile() };
            atomic::fence(atomic::Ordering::Acquire);
            // SAFETY: as above.
            let (c, s, m) = (unsafe { caps.read_volatile() }, unsafe { shift.read_volatile() }, unsafe { mult.read_volatile() });
            atomic::fence(atomic::Ordering::Acquire);
            // SAFETY: as above.
            if unsafe { lock.read_volatile() } == seq {
                rate = (c & CAP_USER_TIME != 0 && m != 0).then(|| TickRate::from_parts(m, s));
                break;
            }
        }
        // SAFETY: `at` is the page mapped by `rate`, unmapped once; nothing refers to it after. A
        // refusal leaves one read-only page mapped, which harms nothing.
        unsafe { libc::munmap(at.cast_mut(), page) };
        rate
    }
}

#[cfg(test)]
mod tests {
    use super::{fixed_point, tick_rate, ticks, ticks_ordered};

    #[test]
    fn fixed_point_fits_slow_and_fast_counters() {
        // A 25 MHz counter: 40 ns a tick.
        let slow = fixed_point(1_000_000_000, 25_000_000);
        assert_eq!(slow.to_duration(25_000_000).as_millis(), 1_000);
        // A 4 GHz counter: a quarter nanosecond a tick.
        let fast = fixed_point(1_000_000_000, 4_000_000_000);
        assert_eq!(fast.to_duration(4_000_000_000).as_millis(), 1_000);
    }

    #[test]
    #[cfg_attr(miri, ignore = "reads the processor's counter and the machine's clocksource")]
    fn the_counter_advances_and_the_rate_is_kept() {
        let a = ticks();
        let b = ticks_ordered();
        assert!(b >= a, "{a:?} then {b:?}");
        // The rate is the machine's; whatever it is, a second call answers the first's.
        assert_eq!(tick_rate(), tick_rate());
    }
}
