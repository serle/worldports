//! The clock's cases: never backwards, a sleep to its deadline, and the wall clock read as the
//! files' times are.

use core::time::Duration;
use std::{format, io::Write as _};

use super::{
    Breach,
    case::{AT_ONCE, Case, LATE, SOON, WAIT},
    fs::Scratch,
};
use crate::{Clock, Fs, OpenOptions, Os, StatxMask, Threads, WallClockId, World};

/// Checks that the world's clock never runs backwards: two reads in order, and a read in another
/// world thread after a read here.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn clock_never_backwards<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("clock_never_backwards", w.clock());
    let clock = w.clock();
    let first = clock.now();
    let second = clock.now();
    case.ensure(second >= first, "clock.now", || format!("answered {first} and then {second}"))?;
    let theirs = clock.clone();
    let mut h = case.setup("threads.spawn", w.threads().spawn("case-clock", move || theirs.now()))?;
    let joined = case.served("threads.join_by", w.threads().join_by(&mut h, case.after(SOON)))?;
    match joined {
        Ok(Some(Ok(later))) => case.ensure(later >= second, "clock.now", || format!("answered {later} in a thread started after this one read {second}")),
        other => Err(case.breach("threads.join_by", format!("answered {other:?} for a thread that reads the clock"))),
    }
}

/// Checks `sleep_by`: it returns no sooner than its deadline and soon after it, and at once for a
/// deadline already passed.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn sleep_by_deadline<W: World>(w: &W) -> Result<(), Breach> {
    let (case, clock) = (Case::new("sleep_by_deadline", w.clock()), w.clock());
    let deadline = case.after(WAIT);
    clock.sleep_by(deadline);
    let woke = clock.now();
    case.ensure(woke >= deadline, "clock.sleep_by", || format!("returned {:?} before its deadline", deadline.saturating_since(woke)))?;
    let late = woke.saturating_since(deadline);
    case.ensure(late < LATE, "clock.sleep_by", || format!("returned {late:?} after its deadline"))?;
    let passed = clock.now();
    clock.sleep_by(passed);
    let took = clock.now().saturating_since(passed);
    case.ensure(took < AT_ONCE, "clock.sleep_by", || format!("took {took:?} for a deadline already passed"))
}

/// Checks that `clock_gettime(Realtime)` is the wall clock the files' times are read on.
///
/// A file written between two readings has its modification time between them, give or take the
/// filesystem's time granularity.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn wall_time_is_wall<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("wall_time_is_wall", w.clock());
    let dir = Scratch::new(w, &case)?;
    let (fs, os) = (w.fs(), w.os());
    let before = os.clock_gettime(WallClockId::Realtime);
    let file = case.setup("fs.open", fs.open(dir.join("stamp"), OpenOptions::new().write(true).create(true)))?;
    case.setup("fs.write", fs.writer(&file).write_all(b"SPX"))?;
    let after = os.clock_gettime(WallClockId::Realtime);
    let stamp = case.setup("fs.statx", fs.statx(&file, StatxMask::MTIME))?.mtime;
    let tick = Duration::from_millis(20);
    let within = before.checked_sub(tick).is_none_or(|b| stamp >= b) && after.checked_add(tick).is_none_or(|a| stamp <= a);
    case.ensure(within, "os.clock_gettime", || format!("read {before} and {after} around a write the file stamps {stamp}"))
}
