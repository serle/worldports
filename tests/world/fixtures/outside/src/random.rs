//! `SeededRandom`: every draw from one stream of a fixed seed, so a bench's run repeats.

use std::{
    io,
    sync::{Arc, Mutex, PoisonError},
};

use worldports::{Random, RandomStream};

/// Randomness from a seed: `fill` draws the next bytes of one stream; `stream(key)` is a stream of
/// the seed and the key alone, so it does not depend on how many draws came before.
#[derive(Clone, Debug)]
pub struct SeededRandom {
    seed: [u8; 32],
    draws: Arc<Mutex<RandomStream>>,
}

impl SeededRandom {
    /// Returns the randomness of `seed`.
    #[must_use]
    pub fn new(seed: [u8; 32]) -> Self {
        Self {
            seed,
            draws: Arc::new(Mutex::new(RandomStream::from_seed(seed))),
        }
    }
}

impl Random for SeededRandom {
    fn fill(&self, buf: &mut [u8]) -> io::Result<()> {
        self.draws.lock().unwrap_or_else(PoisonError::into_inner).fill(buf);
        Ok(())
    }

    fn stream(&self, key: u64) -> io::Result<RandomStream> {
        let mut seed = self.seed;
        for (byte, k) in seed.iter_mut().zip(key.to_le_bytes()) {
            *byte ^= k;
        }
        Ok(RandomStream::from_seed(seed))
    }
}
