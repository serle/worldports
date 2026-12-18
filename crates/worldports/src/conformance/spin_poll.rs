//! The case of the world's spinning poll.

use std::format;

use super::{
    Breach,
    case::{Case, SOON},
};
use crate::{Clock, World};

const SPIN_POLL: &str = "world.spin_poll_by";

/// Checks that [`World::spin_poll_by`] polls until its condition answers, and that at its
/// deadline it still polls.
///
/// A condition that answers on its third poll, with the deadline far off, is polled three
/// times and its answer returned. A condition that never answers, with the deadline already
/// reached, is polled once or twice (the last look) and the call answers `None`: it does not
/// spin past its deadline, and it does not return without looking.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn spin_poll_by_polls_to_its_deadline<W: World>(w: &W) -> Result<(), Breach> {
    let case = Case::new("spin_poll_by_polls_to_its_deadline", w.clock());
    let mut polls = 0u32;
    let found = w.spin_poll_by(case.after(SOON), || {
        polls += 1;
        (polls == 3).then_some(polls)
    });
    case.ensure(found == Some(3) && polls == 3, SPIN_POLL, || {
        format!("answered {found:?} after {polls} polls, where the condition answered 3 on its third poll")
    })?;
    let (mut polls, reached) = (0u32, case.clock.now());
    let found: Option<()> = w.spin_poll_by(reached, || {
        polls += 1;
        None
    });
    case.ensure(found.is_none() && (1..=2).contains(&polls), SPIN_POLL, || {
        format!("answered {found:?} after {polls} polls of a condition that never answers, with the deadline reached: it polls once, or once more as its last look, and answers `None`")
    })
}
