use worldports::Watched;

/// Reads the word by matching its kind: refused, since a new kind of word may be added.
fn widened(word: Watched<'_>) -> u64 {
    match word {
        Watched::U32(w) => u64::from(w.load(std::sync::atomic::Ordering::Acquire)),
        Watched::U64(w) => w.load(std::sync::atomic::Ordering::Acquire),
    }
}

fn main() {
    let word = std::sync::atomic::AtomicU32::new(7);
    let _ = widened(Watched::from(&word));
}
