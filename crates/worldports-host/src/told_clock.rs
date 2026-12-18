//! `ToldClock`: a clock whose calls are told to a kernel.

use core::{
    any::TypeId,
    num::NonZeroI32,
    sync::atomic::{AtomicU64, Ordering},
};
use std::{future::Future, io};

use worldports::{Clock, NO_CODE, Scheduled, SystemCall, Threads, TickRate, TickRateError, Ticks, Timestamp, clock_calls};

use crate::{
    Kernel, Linux, SystemClock, TypedCall,
    kernel::{Entered, enter_sure},
};

/// A clock whose calls are told to a kernel, as the system calls are: what a world hands out.
///
/// The world's other parts hold the clock itself, so a timed wait's own reads of it are told to
/// nobody. Zero-sized over [`SystemClock`] and [`Linux`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ToldClock<C, K> {
    clock: C,
    kernel: K,
}

const _: () = assert!(size_of::<ToldClock<SystemClock, Linux>>() == 0);

impl<C: Clock, K: Kernel> ToldClock<C, K> {
    /// Returns `clock`, its calls told to `kernel`.
    #[inline(always)]
    #[must_use]
    pub const fn new(clock: C, kernel: K) -> Self {
        Self { clock, kernel }
    }

    #[inline(always)]
    #[track_caller]
    fn told<M: SystemCall, T>(&self, call: impl FnOnce(&C) -> T) -> T {
        let info = TypedCall::system::<M>(&|_| Ok(()));
        enter_sure(&self.kernel, &info);
        let entered = Entered::new(&self.kernel, &info);
        let answer = call(&self.clock);
        entered.leave(Ok(()));
        answer
    }
}

/// An async sleep told when it was made, and told its end when dropped: one that is never polled
/// leaves too.
struct Sleeping<K: Kernel> {
    kernel: K,
    pair: u64,
}
impl<K: Kernel> Drop for Sleeping<K> {
    fn drop(&mut self) {
        self.kernel.leave(&TypedCall::system::<clock_calls::SleepByAsync>(&|_| Ok(())).unnested(self.pair), Ok(()));
    }
}

/// A number for one async sleep. [`Linux`] hears nothing, so it takes none.
#[inline(always)]
fn pair<K: 'static>() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    if TypeId::of::<K>() == TypeId::of::<Linux>() { 0 } else { NEXT.fetch_add(1, Ordering::Relaxed) }
}

impl<C: Clock, K: Kernel> Clock for ToldClock<C, K> {
    #[inline(always)]
    #[track_caller]
    fn now(&self) -> Timestamp {
        self.told::<clock_calls::Now, _>(C::now)
    }
    #[inline(always)]
    #[track_caller]
    fn sleep_by(&self, deadline: Timestamp) {
        self.told::<clock_calls::SleepBy, _>(|c| c.sleep_by(deadline));
    }
    #[track_caller]
    fn sleep_by_async(&self, deadline: Timestamp) -> impl Future<Output = ()> + Send + use<C, K> {
        let pair = pair::<K>();
        let (kernel, clock) = (self.kernel.clone(), self.clock.clone());
        enter_sure(&self.kernel, &TypedCall::system::<clock_calls::SleepByAsync>(&|_| Ok(())).unnested(pair));
        let sleeping = Sleeping { kernel, pair };
        async move {
            let _sleeping = sleeping;
            clock.sleep_by_async(deadline).await;
        }
    }
    #[inline(always)]
    #[track_caller]
    fn at_monotonic(&self, nanos: u64) -> Option<Timestamp> {
        self.told::<clock_calls::AtMonotonic, _>(|c| c.at_monotonic(nanos))
    }
    #[inline(always)]
    #[track_caller]
    fn ticks(&self) -> Ticks {
        self.told::<clock_calls::Ticks, _>(C::ticks)
    }
    #[inline(always)]
    #[track_caller]
    fn ticks_ordered(&self) -> Ticks {
        self.told::<clock_calls::TicksOrdered, _>(C::ticks_ordered)
    }
    #[inline(always)]
    #[track_caller]
    fn tick_rate(&self) -> Result<TickRate, TickRateError> {
        let info = TypedCall::system::<clock_calls::TickRate>(&|_| Ok(()));
        if let Err(e) = self.kernel.enter(&info) {
            return Err(TickRateError::Refused(e.raw_os_error().and_then(NonZeroI32::new).unwrap_or(NO_CODE)));
        }
        let entered = Entered::new(&self.kernel, &info);
        let answer = self.clock.tick_rate();
        // Told as the one failure its row lists: the error itself has no code, and making one that
        // carries it would allocate, also over a kernel that hears nothing.
        let unavailable = io::Error::from_raw_os_error(libc::EOPNOTSUPP);
        entered.leave(if answer.is_ok() { Ok(()) } else { Err(&unavailable) });
        answer
    }
}

impl<T: Threads, C: Clock + Scheduled<T>, K: 'static> Scheduled<T> for ToldClock<C, K> {}
