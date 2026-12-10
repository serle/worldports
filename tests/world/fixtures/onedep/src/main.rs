//! Fixture: the README's program, built as production code with one line per crate: the contract
//! and its host. The manifest is the assertion, so this must be its own crate.
//!
//! Its read is labelled (`quotes.read`), so the release scan (`cargo xtask release-scan`) has a
//! site table to look for; its features plant what that scan must find.

use std::{
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
    time::Duration,
};

use worldports::{WallClockId, WallTime, prelude::*};
use worldports_host::Host;

worldports::sites! {
    quotes.read: fs.read_to_string,
}

#[cfg(feature = "workers")]
worldports_host::enable_workers!();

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

    /// Returns the last quote and its age by the wall clock.
    ///
    /// # Errors
    ///
    /// When the file cannot be read, or does not hold `<stamp> <quote>`.
    pub fn last(&self) -> io::Result<(String, Duration)> {
        let text = self.w.at(sites::READ).read_to_string(self.path())?;
        let (stamp, quote) = text.trim_end().split_once(' ').ok_or(io::ErrorKind::InvalidData)?;
        let at: WallTime = stamp.parse().map_err(|_| io::ErrorKind::InvalidData)?; // another process's wall time
        Ok((quote.to_owned(), self.w.os().clock_gettime(WallClockId::Realtime).saturating_since(at)))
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
    #[cfg(feature = "fork_guard")]
    if host.os().fork_guard().is_forked() {
        return ExitCode::FAILURE;
    }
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

    use worldports::{Scheduled, WallClockId, prelude::*};
    use worldports_host::{Host, parts};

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

    impl<T: Threads> Scheduled<T> for FeedDir {}

    impl Env for FeedDir {
        fn args_os(&self) -> Vec<OsString> {
            Vec::new()
        }
        fn var_os(&self, key: &str) -> Option<OsString> {
            (key == "SPX_FEED_DIR").then(|| self.0.clone().into())
        }
        fn vars(&self) -> Vec<(OsString, OsString)> {
            vec![("SPX_FEED_DIR".into(), self.0.clone().into())]
        }
    }

    #[test]
    fn a_quote_ages_by_the_wall_clock() -> std::io::Result<()> {
        let dir = TempDir(std::env::temp_dir().join(format!("spx-quotes-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0)?;
        let reader = QuoteReader::in_world(parts! { env: FeedDir(dir.0.clone()) });
        let stamp = Host.os().clock_gettime(WallClockId::Realtime) - Duration::from_secs(90);
        std::fs::write(dir.0.join("spx.last"), format!("{stamp} 6050.25 6050.50\n"))?;

        let (quote, age) = reader.last()?;
        assert_eq!(quote, "6050.25 6050.50");
        assert!((Duration::from_secs(90)..Duration::from_secs(95)).contains(&age), "{age:?}");
        Ok(())
    }

    #[test]
    fn a_test_build_with_site_tables_reads_the_table() {
        let linked: Vec<_> = worldports::Sites::linked().iter().map(worldports::Sites::rows).collect();
        if cfg!(feature = "site_tables") {
            assert_eq!(linked, [&[("quotes.read", "fs.read_to_string")][..]]);
        } else {
            assert!(linked.is_empty());
        }
    }

    #[test]
    fn production_names_no_world() {
        let _reader: QuoteReader = QuoteReader::new();
    }
}
