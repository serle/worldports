//! The randomness part: `Random`, and `RandomStream`, a reproducible stream of draws.

use core::fmt;
use std::io;

use super::{Scheduled, Threads, unsupported};

/// The world's randomness: one kernel call, `fill`, and the draws derived from it.
///
/// A world that is simulated answers every draw from its run's seed, so a run repeats; `Host`
/// draws from the kernel. Draws on the part come in call order, which threads interleave: a
/// program that wants the same draws under any schedule gives each thread its own
/// [`stream`](Random::stream), and a task handed to a pool a [`RandomStream::from_seed`] seed
/// drawn by the task's creator.
///
/// ```
/// use std::io;
///
/// use worldports::{Random, RandomStream};
///
/// /// Randomness from a fixed seed: every fill draws the next bytes of one stream.
/// #[derive(Clone)]
/// struct Seeded(std::sync::Arc<std::sync::Mutex<RandomStream>>);
///
/// impl Random for Seeded {
///     fn fill(&self, buf: &mut [u8]) -> io::Result<()> {
///         self.0.lock().map_err(|_| io::Error::other("poisoned"))?.fill(buf);
///         Ok(())
///     }
/// }
///
/// let a = Seeded(std::sync::Arc::new(std::sync::Mutex::new(RandomStream::from_seed([7; 32]))));
/// let b = Seeded(std::sync::Arc::new(std::sync::Mutex::new(RandomStream::from_seed([7; 32]))));
/// assert_eq!(a.next_u64()?, b.next_u64()?); // one seed, one sequence
/// # Ok::<(), io::Error>(())
/// ```
#[diagnostic::on_unimplemented(message = "`{Self}` is not a randomness part: it does not implement `Random`", label = "a randomness part implements `fill`")]
pub trait Random: Clone + Send + Sync + 'static {
    /// Fills `buf` with random bytes: the part's one kernel call (`getrandom(2)` on Linux). It
    /// never waits.
    ///
    /// # Errors
    /// `Unsupported` from a part with no randomness; otherwise as `getrandom(2)`.
    fn fill(&self, buf: &mut [u8]) -> io::Result<()>;

    /// Returns 8 random bytes as a `u64`: a [`fill`](Random::fill) of 8 bytes.
    ///
    /// # Errors
    /// As [`fill`](Random::fill).
    fn next_u64(&self) -> io::Result<u64> {
        let mut bytes = [0; 8];
        self.fill(&mut bytes)?;
        Ok(u64::from_ne_bytes(bytes))
    }

    /// Returns a stream of draws for the caller's `key`: by default seeded from 32 bytes of
    /// [`fill`](Random::fill). A simulated world derives it from its run's seed, the key and the
    /// calling thread's own program order, so the stream does not depend on the schedule.
    ///
    /// # Errors
    /// As [`fill`](Random::fill).
    fn stream(&self, key: u64) -> io::Result<RandomStream> {
        let _ = key;
        let mut seed = [0; 32];
        self.fill(&mut seed)?;
        Ok(RandomStream::from_seed(seed))
    }
}

/// The `ChaCha` double rounds of one block: 4 for `ChaCha8`.
const DOUBLE_ROUNDS: usize = 4;

/// "expand 32-byte k", `ChaCha`'s first four words.
const SIGMA: [u32; 4] = [0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574];

/// A stream of draws, a pure function of its seed: `ChaCha8` over a 256-bit key and a 64-bit block
/// counter, with a zero 64-bit nonce.
///
/// It is a value, not a handle: its draws are loads and stores in the program's memory. It is
/// not `Clone`, since a copy would repeat its draws; a forked child that draws from a stream it
/// inherited repeats its parent's draws.
pub struct RandomStream {
    key: [u32; 8],
    counter: u64,
    block: [u8; 64],
    /// Bytes of `block` already drawn.
    used: usize,
}

impl RandomStream {
    /// Returns the stream of `seed`: the same seed always gives the same draws.
    #[must_use]
    pub fn from_seed(seed: [u8; 32]) -> Self {
        let mut key = [0; 8];
        for (word, bytes) in key.iter_mut().zip(seed.as_chunks::<4>().0) {
            *word = u32::from_le_bytes(*bytes);
        }
        Self {
            key,
            counter: 0,
            block: [0; 64],
            used: 64,
        }
    }

    /// Returns the next 8 bytes of the stream as a little-endian `u64`.
    #[must_use = "a draw advances the stream"]
    pub fn next_u64(&mut self) -> u64 {
        let mut bytes = [0; 8];
        self.fill(&mut bytes);
        u64::from_le_bytes(bytes)
    }

    /// Fills `buf` with the stream's next bytes.
    pub fn fill(&mut self, buf: &mut [u8]) {
        let mut out = buf;
        while !out.is_empty() {
            if self.used == self.block.len() {
                self.block = block::<DOUBLE_ROUNDS>(&self.key, [self.counter, 0]);
                self.counter = self.counter.wrapping_add(1);
                self.used = 0;
            }
            let ready = &self.block[self.used..];
            let n = ready.len().min(out.len());
            let (now, rest) = out.split_at_mut(n);
            now.copy_from_slice(&ready[..n]);
            self.used += n;
            out = rest;
        }
    }
}

impl fmt::Debug for RandomStream {
    /// Shows the block counter only: the key is the stream's secret.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RandomStream").field("counter", &self.counter).finish_non_exhaustive()
    }
}

/// `ChaCha`'s quarter round on four of the state's words.
#[inline(always)]
const fn quarter(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(7);
}

/// One `ChaCha` block of `R` double rounds: the key, then words 12–15 as two 64-bit halves (the
/// block counter and the nonce), serialised little-endian.
fn block<const R: usize>(key: &[u32; 8], [counter, nonce]: [u64; 2]) -> [u8; 64] {
    let mut start = [0; 16];
    start[..4].copy_from_slice(&SIGMA);
    start[4..12].copy_from_slice(key);
    for (words, half) in start[12..].as_chunks_mut::<2>().0.iter_mut().zip([counter, nonce]) {
        let [a, b, c, d, e, f, g, h] = half.to_le_bytes();
        *words = [u32::from_le_bytes([a, b, c, d]), u32::from_le_bytes([e, f, g, h])];
    }
    let mut s = start;
    for _ in 0..R {
        quarter(&mut s, 0, 4, 8, 12);
        quarter(&mut s, 1, 5, 9, 13);
        quarter(&mut s, 2, 6, 10, 14);
        quarter(&mut s, 3, 7, 11, 15);
        quarter(&mut s, 0, 5, 10, 15);
        quarter(&mut s, 1, 6, 11, 12);
        quarter(&mut s, 2, 7, 8, 13);
        quarter(&mut s, 3, 4, 9, 14);
    }
    let mut out = [0; 64];
    for ((bytes, word), first) in out.as_chunks_mut::<4>().0.iter_mut().zip(s).zip(start) {
        *bytes = word.wrapping_add(first).to_le_bytes();
    }
    out
}

/// The randomness of a world that has none: every call answers `Unsupported`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct NoRandom;

impl Random for NoRandom {
    fn fill(&self, _buf: &mut [u8]) -> io::Result<()> {
        Err(unsupported())
    }
}

impl<T: Threads> Scheduled<T> for NoRandom {}

#[cfg(test)]
mod tests {
    use super::{RandomStream, block};

    /// The core is `ChaCha`: with 10 double rounds it gives RFC 8439's block test vector (§2.3.2:
    /// key 00..1f, counter 1, nonce 00:00:00:09:00:00:00:4a:00:00:00:00).
    #[test]
    fn the_core_is_rfc_8439s_chacha20_at_ten_double_rounds() {
        let mut key = [0; 8];
        for (i, w) in key.iter_mut().enumerate() {
            let b = u8::try_from(4 * i).expect("under 32");
            *w = u32::from_le_bytes([b, b + 1, b + 2, b + 3]);
        }
        // Word 12 is the 32-bit counter 1, words 13–15 the nonce: as two 64-bit halves.
        let counter = 1 | (0x0900_0000_u64 << 32);
        let nonce = 0x4a00_0000_u64;
        let out = block::<10>(&key, [counter, nonce]);
        assert_eq!(out[..16], [0x10, 0xf1, 0xe7, 0xe4, 0xd1, 0x3b, 0x59, 0x15, 0x50, 0x0f, 0xdd, 0x1f, 0xa3, 0x20, 0x71, 0xc4]);
    }

    /// One seed gives one sequence however it is drawn; another seed another.
    #[test]
    fn a_stream_is_a_function_of_its_seed() {
        let mut whole = RandomStream::from_seed([3; 32]);
        let mut one = [0; 100];
        whole.fill(&mut one);
        let mut pieces = RandomStream::from_seed([3; 32]);
        let mut two = [0; 100];
        let (a, b) = two.split_at_mut(13);
        pieces.fill(a);
        pieces.fill(b);
        assert_eq!(one, two);
        let mut other = RandomStream::from_seed([4; 32]);
        assert_ne!(other.next_u64(), RandomStream::from_seed([3; 32]).next_u64());
        assert_eq!(format!("{whole:?}"), "RandomStream { counter: 2, .. }");
    }
}
