//! The randomness's cases: fills that differ, a draw, and a stream.

use std::{format, vec};

use super::{Breach, case::Case};
use crate::{Random, World};

/// Checks the randomness: two 4 KiB fills each answer and differ, `next_u64` answers, and a
/// stream draws.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn random_fills<W: World>(w: &W) -> Result<(), Breach> {
    let (case, random) = (Case::new("random_fills", w.clock()), w.random());
    let (mut a, mut b) = (vec![0u8; 4096], vec![0u8; 4096]);
    case.setup("random.fill", random.fill(&mut a))?;
    case.setup("random.fill", random.fill(&mut b))?;
    case.ensure(a != b, "random.fill", || "answered the same 4 KiB twice".into())?;
    case.ensure(a.iter().any(|&x| x != 0), "random.fill", || "left 4 KiB of zeros".into())?;
    let one = case.setup("random.next_u64", random.next_u64())?;
    let two = case.setup("random.next_u64", random.next_u64())?;
    case.ensure(one != two, "random.next_u64", || format!("answered {one} twice"))?;
    let mut s = case.setup("random.stream", random.stream(7))?;
    let (x, y) = (s.next_u64(), s.next_u64());
    case.ensure(x != y, "random.stream", || format!("drew {x} twice in a row"))
}
