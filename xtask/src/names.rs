//! The `names` lane: no private name, personal address or local path in what can be published,
//! the shipped files, the history, and the names, messages and taggers of the refs that are
//! pushed.

use std::{env, fs, io, path::Path};

use crate::{Failure, Lane, git, git_in, root};

/// The environment variable holding the comma-separated words no shipped file or commit may
/// contain. The list lives outside the repository, because the list itself would name them.
const NAMES_VAR: &str = "WORLDPORTS_PRIVATE_NAMES";

/// The one local path the history may hold: forktools' repository, which the workspace pinned by
/// revision before forktools was published. Built from pieces, as the lane's own word for the
/// home directory is, so this file never spells it.
fn pinned_source() -> String {
    format!("file:///{}/serle/projects/rust/forktools", "home")
}

/// Scans what a push publishes: the shipped files, the history of `main`, of the branch `HEAD` is
/// on, of every tag and of each branch in `also` (one pushed by name), and those refs' names,
/// tag messages and tagger addresses.
pub(crate) fn names(also: &[String]) -> Lane {
    let words = env::var(NAMES_VAR).map_err(|_| Failure::Step(format!("set {NAMES_VAR} to the comma-separated words to refuse")))?;
    let mut words: Vec<String> = words.split(',').map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect();
    words.push(format!("/{}/", "home"));
    let root = root()?;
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
        hits.extend(words.iter().filter(|w| mentions(&text, w)).map(|w| format!("{file}: {w}")));
    }
    let tips = published_tips(also);
    let tips: Vec<&str> = tips.iter().map(String::as_str).collect();
    let history = git(&[&["log", "-p", "--format=%H %an <%ae> | %cn <%ce>%n%B"][..], &tips].concat())?.replace(&pinned_source(), "");
    hits.extend(words.iter().filter(|w| mentions(&history, w)).map(|w| format!("history: {w}")));
    let refs = published_refs(&root, also)?;
    hits.extend(words.iter().filter(|w| mentions(&refs, w)).map(|w| format!("refs: {w}")));
    let addresses = git(&[&["log", "--format=%ae%n%ce"][..], &tips].concat())? + &taggers(&root)?;
    hits.extend(addresses.lines().filter(|who| !who.ends_with("@users.noreply.github.com")).map(|who| format!("address {who}")));
    hits.sort();
    hits.dedup();
    if hits.is_empty() { Ok(()) } else { Err(Failure::Step(format!("refused words found: {hits:?}"))) }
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

    use super::{mentions, published_refs, published_tips, taggers};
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
    fn a_detached_head_adds_no_branch() {
        let repo = Repo::new("detached");
        repo.git(&["switch", "--quiet", "--detach"]);
        assert!(repo.refs().contains("refs/heads/main"));
    }
}
