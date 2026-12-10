//! Conformance of the randomness: fills that differ, and streams that are a function of their
//! seed.
//!
//! Doors: `random.fill`, `random.next_u64`, `random.stream`.

use outside::{Bench, SeededRandom};
use worldports::{Random, RandomStream, World};
use worldports_host::{Host, parts};

use crate::{alike, kernel::counted};

/// Two 4 KiB fills, which differ; a draw of 8 bytes; a stream, whose draws differ from another's.
pub(crate) fn fills<W: World>(w: &W) -> Vec<String> {
    let random = w.random();
    let mut a = vec![0; 4096];
    let mut b = vec![0; 4096];
    let filled = (random.fill(&mut a), random.fill(&mut b));
    let mut one = random.stream(7).expect("a stream");
    let mut two = random.stream(7).expect("a stream");
    vec![
        format!("filled {filled:?}, differ {}", a != b),
        format!("drew {}", random.next_u64().is_ok()),
        format!("two streams differ {}", one.next_u64() != two.next_u64()),
    ]
}

/// Doors: `random.fill`, `random.next_u64`, `random.stream`.
#[test]
#[cfg_attr(miri, ignore = "`getrandom` is a foreign call Miri cannot make")]
fn fills_answer_alike() {
    let system = fills(&Host);
    assert_eq!(system, ["filled (Ok(()), Ok(())), differ true", "drew true", "two streams differ true"]);
    alike(&system, &fills(&parts! {}));
    alike(&system, &fills(&counted()));
}

/// A seeded part repeats: one seed and key give one stream, whatever was drawn before it.
#[test]
fn a_seeded_stream_does_not_follow_earlier_draws() {
    let bench = Bench::new();
    let first = bench.random().stream(42).expect("a stream").next_u64();
    bench.random().fill(&mut [0; 100]).expect("a fill");
    let again = bench.random().stream(42).expect("a stream").next_u64();
    assert_eq!(first, again);
    let same = SeededRandom::new([0x5e; 32]);
    assert_eq!(same.next_u64().ok(), Bench::new().random().next_u64().ok());
    assert_ne!(RandomStream::from_seed([1; 32]).next_u64(), first);
}
