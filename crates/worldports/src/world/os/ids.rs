//! The kernel's numbers for a process, a thread and a process group, each its own type, and how a
//! process ended.

use core::num::NonZeroI32;

use super::Signal;

/// Writes an ID newtype over a positive `i32`: `from_raw`, `as_raw`.
macro_rules! id {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(transparent)]
        pub struct $name(NonZeroI32);

        impl $name {
            /// Returns the ID `n`, if it names one (positive).
            #[must_use]
            pub const fn from_raw(n: i32) -> Option<Self> {
                if n <= 0 {
                    return None;
                }
                match NonZeroI32::new(n) {
                    Some(v) => Some(Self(v)),
                    None => None,
                }
            }
            /// Returns its number.
            #[must_use]
            pub const fn as_raw(self) -> i32 {
                self.0.get()
            }
        }
    };
}

id! {
    /// One process's ID in the caller's namespace: never 0 or negative.
    Pid
}

id! {
    /// One thread's ID (`gettid(2)`): a thread is not a process, so a `Tid` is never a [`Pid`].
    Tid
}

id! {
    /// A process group's ID: the ID of the process that leads it, as its own type.
    Pgid
}

impl Pid {
    /// PID 1, `init`: the parent an orphan is given.
    pub const INIT: Self = Self(NonZeroI32::new(1).expect("invariant: 1 is non-zero"));
}

impl Pgid {
    /// Returns the group `leader` leads, or would lead: a group's ID is its leader's PID.
    #[must_use]
    pub const fn led_by(leader: Pid) -> Self {
        Self(leader.0)
    }
}

/// How a process ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExitStatus {
    /// It exited with this code: the low byte of what it passed to `exit`, all the kernel keeps.
    Exited(u8),
    /// A signal ended it.
    Signalled(Signal),
}
