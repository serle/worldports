//! The `names` lane: no private name, personal address or local path in what can be published,
//! the shipped files, the history, and the names, messages and taggers of the refs that are
//! pushed.

use std::{
    env, fs,
    io::{self, Write as _},
    path::Path,
};

use crate::{Failure, Lane, git, git_in, root};

/// The environment variable holding the comma-separated words no shipped file or commit may
/// contain. The list lives outside the repository, because the list itself would name them.
const NAMES_VAR: &str = "WORLDPORTS_DENY_NAMES";

/// The configuration key that says whose clone this is (`git config worldports.names
/// contributor`). Without it the clone is the owner's, and the lane needs the list.
const MODE_KEY: &str = "worldports.names";

/// What GitHub commits as when it makes a commit itself (a merge, an edit on the site).
const GITHUB: &str = "noreply@github.com";

/// The paths of the owner's machine that nothing published names, whoever runs the lane. Built
/// from pieces, so this file does not name them.
fn local_paths() -> [String; 2] {
    [format!("/{}/", "home"), format!("~/{}/", "projects")]
}

/// The private folder, which no shipped file names but the ignore file that keeps it out. The
/// history is not held to it: releases already made cite it.
fn private_folder() -> String {
    format!(".{}/", "notes")
}

/// The one local path the history may hold: forktools' repository, which the workspace pinned by
/// revision before forktools was published. Built from pieces, as the lane's own word for the
/// home directory is, so this file never spells it.
fn pinned_source() -> String {
    format!("file:///{}/serle/projects/rust/forktools", "home")
}

/// Scans what a push publishes: the shipped files, the history of `main`, of the branch `HEAD` is
/// on, of every tag and of each branch in `also` (one pushed by name), and those refs' names,
/// tag messages and tagger addresses.
///
/// The owner's clone fails without the list, an empty one included. A contributor's clone, which
/// says so in its configuration, scans for local paths and addresses alone and says what it left.
pub(crate) fn names(also: &[String]) -> Lane {
    let root = root()?;
    // A key that is not set fails the command: the clone is then the owner's.
    let mode = git_in(&root, &["config", "--get", MODE_KEY]).unwrap_or_default();
    let mut words = private_words(mode.trim(), env::var(NAMES_VAR).ok().as_deref())?;
    words.extend(local_paths());
    let mut hits = Vec::new();
    for file in git(&["ls-files"])?.lines() {
        let bytes = match fs::read(root.join(file)) {
            Ok(bytes) => bytes,
            // Deleted in the work tree: the history scan reads what was committed.
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(Failure::Step(format!("{file}: {e}"))),
        };
        // Lossily, so a file that is not UTF-8 is scanned, not skipped.
        let text = String::from_utf8_lossy(&bytes);
        let read = plain(&text);
        let named = |w: &String| mentions(&text, w) || mentions(&read, w);
        hits.extend(words.iter().filter(|w| named(w)).map(|w| format!("{file}: {w}")));
        if file != ".gitignore" && named(&private_folder()) {
            hits.push(format!("{file}: {}", private_folder()));
        }
    }
    let tips = published_tips(also);
    let tips: Vec<&str> = tips.iter().map(String::as_str).collect();
    let history = git(&[&["log", "-p", "--diff-merges=separate", "--format=%H %an <%ae> | %cn <%ce>%n%B"][..], &tips].concat())?.replace(&pinned_source(), "");
    hits.extend(words.iter().filter(|w| mentions(&history, w)).map(|w| format!("history: {w}")));
    let refs = published_refs(&root, also)?;
    hits.extend(words.iter().filter(|w| mentions(&refs, w)).map(|w| format!("refs: {w}")));
    let addresses = git(&[&["log", "--format=%ae%n%ce"][..], &tips].concat())? + &taggers(&root)?;
    hits.extend(addresses.lines().filter(|who| !is_public(who)).map(|who| format!("address {who}")));
    hits.sort();
    hits.dedup();
    if hits.is_empty() { Ok(()) } else { Err(Failure::Step(format!("refused words found: {hits:?}"))) }
}

/// The private words to refuse: the list's, or none in a contributor's clone. An owner's clone with
/// no list, or an empty one (what an unset secret gives), is refused rather than passed unread.
fn private_words(mode: &str, list: Option<&str>) -> Result<Vec<String>, Failure> {
    let words: Vec<String> = list.unwrap_or_default().split(',').map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect();
    match (mode, words.is_empty()) {
        (_, false) => Ok(words),
        ("contributor", true) => {
            let _ = writeln!(io::stderr(), "xtask names: list scan skipped: contributor clone");
            Ok(words)
        }
        _ => Err(Failure::Step(format!(
            "set {NAMES_VAR} to the comma-separated words to refuse (a contributor's clone has none: `git config {MODE_KEY} contributor`)"
        ))),
    }
}

/// Whether a commit may carry address `who`: a GitHub no-reply address, or GitHub's own.
fn is_public(who: &str) -> bool {
    who.ends_with("@users.noreply.github.com") || who == GITHUB
}

/// Returns `text` as a reader of the rendered page or the compiled string sees it: with no
/// invisible characters, and with each HTML, percent, `\\x` and `\\u` escape replaced by its
/// character.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let (read, len) = escape(rest).unwrap_or((c, c.len_utf8()));
        // The soft hyphen, the zero-width characters, the direction marks, the word joiner and the
        // byte-order mark print nothing.
        if !matches!(read, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{feff}') {
            out.push(read);
        }
        rest = &rest[len..];
    }
    out
}

/// The character an escape at the start of `text` stands for, and the escape's length.
fn escape(text: &str) -> Option<(char, usize)> {
    let hex = |digits: &str| u32::from_str_radix(digits, 16).ok().and_then(char::from_u32);
    let until = |from: usize, end: char| {
        text.get(from..)
            .and_then(|t| t.find(end))
            .filter(|n| (1..=8).contains(n))
            .map(|n| (&text[from..from + n], from + n + 1))
    };
    if let Some((digits, len)) = text.starts_with("&#").then(|| until(2, ';')).flatten() {
        let read = digits.strip_prefix(['x', 'X']).map_or_else(|| digits.parse().ok().and_then(char::from_u32), hex);
        return read.map(|c| (c, len));
    }
    if let Some((digits, len)) = text.starts_with("\\u{").then(|| until(3, '}')).flatten() {
        return hex(digits).map(|c| (c, len));
    }
    let two = |from: usize| {
        text.get(from..from + 2)
            .filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(hex)
            .filter(char::is_ascii)
            .map(|c| (c, from + 2))
    };
    match text.as_bytes() {
        [b'%', ..] => two(1),
        [b'\\', b'x', ..] => two(2),
        _ => None,
    }
}

/// The revisions whose history a push publishes: `main`, `HEAD`, every tag, and the branches
/// named in `also`.
fn published_tips(also: &[String]) -> Vec<String> {
    ["main", "HEAD", "--tags"].into_iter().map(str::to_owned).chain(also.iter().cloned()).collect()
}

/// Returns the names, and messages, of the refs of the repository at `dir` that a push publishes:
/// `main`, the branch `HEAD` is on, every tag with its message, and the branches named in `also`.
/// A local branch that is never pushed is not among them.
fn published_refs(dir: &Path, also: &[String]) -> Result<String, Failure> {
    let named: Vec<String> = also.iter().map(|b| format!("refs/heads/{b}")).collect();
    let mut args = vec!["for-each-ref", "--format=%(refname)%0a%(contents)", "refs/heads/main", "refs/tags"];
    args.extend(named.iter().map(String::as_str));
    let mut refs = git_in(dir, &args)?;
    // A detached `HEAD` is on no branch: there is no name to add.
    if let Ok(branch) = git_in(dir, &["symbolic-ref", "--quiet", "HEAD"]) {
        refs.push_str(&branch);
    }
    Ok(refs)
}

/// Returns the address of each annotated tag's tagger, one a line.
fn taggers(dir: &Path) -> Result<String, Failure> {
    let said = git_in(dir, &["for-each-ref", "--format=%(taggeremail)", "refs/tags"])?;
    Ok(said
        .lines()
        .map(|l| l.trim_start_matches('<').trim_end_matches('>'))
        .filter(|l| !l.is_empty())
        .map(|l| format!("{l}\n"))
        .collect())
}

/// Whether `text` names `word` (lowercase) as a word of its own, in any case: `acme-rs`,
/// `acme_core` and `AcmeCore` name `acme`, `acmes` does not.
fn mentions(text: &str, word: &str) -> bool {
    let lowered = text.to_ascii_lowercase();
    lowered.match_indices(word).any(|(at, _)| {
        let end = at + word.len();
        let before = text[..at].chars().next_back();
        let first = text[at..].chars().next();
        let last = text[..end].chars().next_back();
        let after = text[end..].chars().next();
        // A camel-case join starts a word with a capital after a small letter.
        let starts = !before.is_some_and(char::is_alphabetic) || (before.is_some_and(char::is_lowercase) && first.is_some_and(char::is_uppercase));
        let ends = !after.is_some_and(char::is_alphabetic) || (last.is_some_and(char::is_lowercase) && after.is_some_and(char::is_uppercase));
        starts && ends
    })
}

#[cfg(test)]
mod tests {
    use std::{env, fs, path::PathBuf, process};

    use super::{is_public, mentions, plain, private_words, published_refs, published_tips, taggers};
    use crate::git_in;

    /// A fresh repository with one commit on `main`, removed on drop.
    struct Repo(PathBuf);

    impl Repo {
        fn new(name: &str) -> Self {
            let dir = env::temp_dir().join(format!("xtask-names-{name}-{}", process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("a scratch directory");
            let repo = Self(dir);
            repo.git(&["init", "--quiet", "--initial-branch=main"]);
            repo.git(&["commit", "--quiet", "--allow-empty", "--message", "SPX close"]);
            repo
        }

        fn git(&self, args: &[&str]) -> String {
            let mut all = vec![
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@users.noreply.github.com",
                "-c",
                "tag.gpgSign=false",
                "-c",
                "commit.gpgSign=false",
            ];
            all.extend_from_slice(args);
            git_in(&self.0, &all).expect("git runs")
        }

        fn refs(&self) -> String {
            published_refs(&self.0, &[]).expect("the refs").to_lowercase()
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_tags_name_and_message_are_scanned() {
        let repo = Repo::new("tags");
        repo.git(&["tag", "v1-acme"]);
        repo.git(&["tag", "--annotate", "v2", "--message", "built for globex"]);
        let refs = repo.refs();
        assert!(mentions(&refs, "acme"), "{refs}");
        assert!(mentions(&refs, "globex"), "{refs}");
    }

    #[test]
    fn main_and_the_branch_being_pushed_are_scanned_and_a_local_one_is_not() {
        let repo = Repo::new("branches");
        repo.git(&["branch", "initech-local"]);
        repo.git(&["switch", "--quiet", "--create", "umbrella-work"]);
        let refs = repo.refs();
        assert!(mentions(&refs, "main"), "{refs}");
        assert!(mentions(&refs, "umbrella"), "the branch HEAD is on: {refs}");
        assert!(!mentions(&refs, "initech"), "a branch never pushed: {refs}");
    }

    #[test]
    fn a_branch_pushed_by_name_is_scanned() {
        let repo = Repo::new("named");
        repo.git(&["branch", "hooli-fix"]);
        assert!(!mentions(&repo.refs(), "hooli"));
        let refs = published_refs(&repo.0, &["hooli-fix".to_owned()]).expect("the refs");
        assert!(mentions(&refs, "hooli"), "{refs}");
    }

    #[test]
    fn a_commit_only_a_tag_reaches_is_in_the_history() {
        let repo = Repo::new("tag-only");
        repo.git(&["switch", "--quiet", "--create", "side"]);
        repo.git(&["commit", "--quiet", "--allow-empty", "--message", "for vandelay"]);
        repo.git(&["tag", "v9"]);
        repo.git(&["switch", "--quiet", "main"]);
        repo.git(&["branch", "--quiet", "-D", "side"]);
        let tips = published_tips(&[]);
        let tips: Vec<&str> = tips.iter().map(String::as_str).collect();
        let history = repo.git(&[&["log", "--format=%B"][..], &tips].concat());
        assert!(mentions(&history, "vandelay"), "{history}");
    }

    #[test]
    fn a_taggers_address_is_read() {
        let repo = Repo::new("tagger");
        git_in(
            &repo.0,
            &[
                "-c",
                "user.name=me",
                "-c",
                "user.email=me@private.example",
                "-c",
                "tag.gpgSign=false",
                "tag",
                "--annotate",
                "v3",
                "--message",
                "SPX",
            ],
        )
        .expect("git runs");
        assert_eq!(taggers(&repo.0).expect("the taggers"), "me@private.example\n");
    }

    #[test]
    fn a_word_is_found_in_any_case_and_in_a_camel_case_join() {
        for named in ["acme-rs", "acme_core", "AcmeCore", "MyAcme", "ACME", "the acme."] {
            assert!(mentions(named, "acme"), "{named}");
        }
        for not in ["acmes", "Acmes", "nonacme", "ACMEs"] {
            assert!(!mentions(not, "acme"), "{not}");
        }
    }

    #[test]
    fn an_owners_clone_needs_a_list_and_a_contributors_says_it_has_none() {
        assert_eq!(private_words("", Some("Acme, globex,")).expect("a list"), ["acme", "globex"]);
        for empty in [None, Some(""), Some(" , ")] {
            assert!(private_words("", empty).is_err() && private_words("owner", empty).is_err(), "{empty:?}");
            assert!(private_words("contributor", empty).expect("no list is asked for").is_empty());
        }
        assert_eq!(private_words("contributor", Some("acme")).expect("a list"), ["acme"], "a list that is there is read");
    }

    #[test]
    fn a_word_is_found_through_an_escape_and_past_a_character_that_prints_nothing() {
        for hidden in ["ac&#109;e", "ac&#x6d;e", "a%63me", r"ac\x6de", r"ac\u{6d}e", "ac\u{200b}me", "ac\u{ad}me", "\u{feff}acme"] {
            assert!(mentions(&plain(hidden), "acme"), "{hidden}");
        }
        for same in ["100% sure", "&#; &amp;", r"\xzz \u{} \u{110000}", "50%é", "%", "SPX 5912.25"] {
            assert_eq!(plain(same), same);
        }
    }

    #[test]
    fn a_public_address_is_a_no_reply_one() {
        assert!(is_public("7+me@users.noreply.github.com") && is_public("noreply@github.com"));
        assert!(!is_public("me@private.example") && !is_public("other-noreply@github.com"));
    }

    #[test]
    fn a_detached_head_adds_no_branch() {
        let repo = Repo::new("detached");
        repo.git(&["switch", "--quiet", "--detach"]);
        assert!(repo.refs().contains("refs/heads/main"));
    }
}
