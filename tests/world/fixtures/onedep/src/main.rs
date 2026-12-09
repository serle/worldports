//! Fixture: the README's program, built as production code with a one-line dependency on
//! worldports. The manifest is the assertion, so this must be its own crate.

use std::{
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
    time::Duration,
};

use worldports::{Host, Timestamp, prelude::*};

/// Reads the last SPX quote the feed handler wrote, `<stamp> <bid> <ask>`.
#[derive(Default)]
pub struct QuoteReader<W: World = Host> {
    w: W,
}

impl QuoteReader {
    /// Returns a reader of the real feed directory.
    #[must_use]
    pub fn new() -> Self {
        Self::in_world(Host)
    }
}

impl<W: World> QuoteReader<W> {
    /// Returns a reader in world `w`.
    pub fn in_world(w: W) -> Self {
        Self { w }
    }

    fn path(&self) -> PathBuf {
        let dir = self.w.env().var("SPX_FEED_DIR").unwrap_or_else(|| "/var/feeds".to_owned());
        PathBuf::from(dir).join("spx.last")
    }

    /// Returns the last quote and its age on the world's clock.
    ///
    /// # Errors
    ///
    /// When the file cannot be read, or does not hold `<stamp> <quote>`.
    pub fn last(&self) -> io::Result<(String, Duration)> {
        let text = self.w.fs().read_to_string(self.path())?;
        let (stamp, quote) = text.trim_end().split_once(' ').ok_or(io::ErrorKind::InvalidData)?;
        let at = Timestamp::parse_rfc3339(stamp).map_err(|_| io::ErrorKind::InvalidData)?;
        Ok((quote.to_owned(), self.w.clock().now().saturating_since(at)))
    }
}

fn main() -> ExitCode {
    let mut out = io::stderr();
    let host = match Host::checked() {
        Ok(host) => host,
        Err(e) => {
            let _ = writeln!(out, "{e}");
            return ExitCode::FAILURE;
        }
    };
    match QuoteReader::in_world(host).last() {
        Ok((quote, age)) => {
            let _ = writeln!(io::stdout(), "SPX {quote}, {}s old", age.as_secs());
            ExitCode::SUCCESS
        }
        Err(e) => {
            let _ = writeln!(out, "no SPX quote: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsString, path::PathBuf, time::Duration};

    use worldports::{ManualClock, parts, prelude::*};

    use super::QuoteReader;

    /// The test's directory, removed when the test ends, passed or failed.
    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The test's environment: one variable.
    #[derive(Clone)]
    struct FeedDir(PathBuf);

    impl Env for FeedDir {
        fn var(&self, key: &str) -> Option<String> {
            (key == "SPX_FEED_DIR").then(|| self.0.display().to_string())
        }
        fn var_os(&self, key: &str) -> Option<OsString> {
            self.var(key).map(OsString::from)
        }
        fn vars(&self) -> Vec<(OsString, OsString)> {
            vec![("SPX_FEED_DIR".into(), self.0.clone().into())]
        }
    }

    #[test]
    fn a_quote_ages_with_the_clock() -> std::io::Result<()> {
        let dir = TempDir(std::env::temp_dir().join(format!("spx-quotes-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0)?;
        std::fs::write(dir.0.join("spx.last"), "2026-12-09T14:30:00Z 6050.25 6050.50\n")?;

        let clock = ManualClock::at("2026-12-09T14:30:00Z");
        let reader = QuoteReader::in_world(parts! { clock: clock.clone(), env: FeedDir(dir.0.clone()) });

        clock.advance(Duration::from_secs(90));
        assert_eq!(reader.last()?, ("6050.25 6050.50".to_owned(), Duration::from_secs(90)));
        Ok(())
    }

    #[test]
    fn production_names_no_world() {
        let _reader: QuoteReader = QuoteReader::new();
    }
}
