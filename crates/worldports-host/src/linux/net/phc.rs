//! A card's hardware clock: opened read-only, read through its dynamic clock id, and sampled
//! against the wall clock with `PTP_SYS_OFFSET_EXTENDED`.

use core::time::Duration;
use std::{
    ffi::CString,
    io,
    os::fd::{AsRawFd, BorrowedFd, OwnedFd},
};

use super::{check, owned};
use worldports::{PhcOffset, PhcTime, WallTime};

/// `PTP_MAX_SAMPLES`.
const MAX_SAMPLES: usize = 25;
/// `PTP_SYS_OFFSET_EXTENDED`: `_IOWR('=', 9, struct ptp_sys_offset_extended)`.
const PTP_SYS_OFFSET_EXTENDED: libc::c_ulong = 0xc4c0_3d09;

/// The kernel's `struct ptp_clock_time`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PtpClockTime {
    sec: i64,
    nsec: u32,
    reserved: u32,
}

/// The kernel's `struct ptp_sys_offset_extended`: per sample, the wall clock, the card's clock,
/// the wall clock again.
#[repr(C)]
struct PtpSysOffsetExtended {
    n_samples: u32,
    clockid: libc::clockid_t,
    rsv: [u32; 2],
    ts: [[PtpClockTime; 3]; MAX_SAMPLES],
}

const _: () = assert!(size_of::<PtpSysOffsetExtended>() == 1216, "the kernel's struct size, in the request number");

/// Opens `/dev/ptp<index>` read-only.
pub(crate) fn phc_open(index: u32) -> io::Result<OwnedFd> {
    let path = CString::new(format!("/dev/ptp{index}")).expect("no NUL in a formatted number");
    // SAFETY: `path` is a NUL-terminated string, live for the call; the descriptor returned is new.
    let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
    // SAFETY: `fd` is the call's result: -1, or a new descriptor nobody else owns.
    unsafe { owned(fd) }
}

/// The dynamic clock id of clock descriptor `fd` (`FD_TO_CLOCKID`).
fn clock_id(fd: BorrowedFd<'_>) -> libc::clockid_t {
    ((!fd.as_raw_fd()) << 3) | 3
}

/// `clock_gettime(2)` on `fd`'s dynamic clock.
pub(crate) fn phc_gettime(fd: BorrowedFd<'_>) -> io::Result<PhcTime> {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` is writable; a clock id the kernel does not know answers `EINVAL`.
    check(unsafe { libc::clock_gettime(clock_id(fd), &raw mut ts) })?;
    Ok(PhcTime {
        secs: ts.tv_sec,
        nanos: u32::try_from(ts.tv_nsec).unwrap_or_default(),
    })
}

/// `ioctl(PTP_SYS_OFFSET_EXTENDED)` on `fd` with `samples` samples against `CLOCK_REALTIME`: the
/// narrowest.
///
/// # Safety
/// `fd` is a PTP clock's descriptor: another driver may read the request number as its own and
/// write past the struct.
///
/// # Errors
/// `EINVAL` for `samples` 0 or above 25, before any call; as the `ioctl`.
pub(crate) unsafe fn phc_offset(fd: BorrowedFd<'_>, samples: u8) -> io::Result<PhcOffset> {
    if samples == 0 || usize::from(samples) > MAX_SAMPLES {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    let mut req = PtpSysOffsetExtended {
        n_samples: u32::from(samples),
        clockid: libc::CLOCK_REALTIME,
        rsv: [0; 2],
        ts: [[PtpClockTime::default(); 3]; MAX_SAMPLES],
    };
    // SAFETY: the caller's contract: `fd` is a PTP clock, whose driver reads and writes `req`, a
    // live struct of the size the request number states.
    check(unsafe { libc::ioctl(fd.as_raw_fd(), PTP_SYS_OFFSET_EXTENDED, &raw mut req) })?;
    narrowest(&req.ts[..usize::from(samples)]).ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))
}

/// Nanoseconds since the epoch of a `ptp_clock_time`.
fn nanos(t: PtpClockTime) -> i128 {
    i128::from(t.sec) * 1_000_000_000 + i128::from(t.nsec)
}

/// The sample whose two wall readings are closest: the card's clock, the wall clock between them,
/// and their distance.
fn narrowest(samples: &[[PtpClockTime; 3]]) -> Option<PhcOffset> {
    let [before, phc, after] = *samples.iter().min_by_key(|[before, _, after]| nanos(*after) - nanos(*before))?;
    let window = (nanos(after) - nanos(before)).max(0);
    let wall = nanos(before) + window / 2;
    Some(PhcOffset {
        phc: PhcTime { secs: phc.sec, nanos: phc.nsec },
        wall: WallTime::from_unix_nanos(i64::try_from(wall).ok()?),
        window: Duration::from_nanos(u64::try_from(window).ok()?),
    })
}

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use super::{PtpClockTime, narrowest};

    const fn at(sec: i64, nsec: u32) -> PtpClockTime {
        PtpClockTime { sec, nsec, reserved: 0 }
    }

    #[test]
    fn the_narrowest_sample_answers() {
        let samples = [[at(10, 0), at(47, 500), at(10, 900)], [at(11, 0), at(48, 300), at(11, 200)]];
        let offset = narrowest(&samples).expect("a sample");
        assert_eq!((offset.phc.secs, offset.phc.nanos, offset.window), (48, 300, Duration::from_nanos(200)));
        assert_eq!(offset.wall.as_unix_nanos(), 11_000_000_100);
        assert_eq!(offset.offset_nanos(), 37_000_000_200);
        assert!(narrowest(&[]).is_none());
    }
}
