//! The `names` lane: no private name, personal address or local path in what can be published,
//! the shipped files, the history, and the names and messages of the refs that are pushed.

use std::{env, fs, path::Path};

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

pub(crate) fn names() -> Lane {
    let words = env::var(NAMES_VAR).map_err(|_| Failure::Step(format!("set {NAMES_VAR} to the comma-separated words to refuse")))?;
    let mut words: Vec<String> = words.split(',').map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect();
    words.push(format!("/{}/", "home"));
    let files = git(&["ls-files"])?;
    let mut hits = Vec::new();
    for file in files.lines() {
        let text = fs::read_to_string(root()?.join(file)).unwrap_or_default().to_lowercase();
        hits.extend(words.iter().filter(|w| mentions(&text, w)).map(|w| format!("{file}: {w}")));
    }
    // The history that can be published: `main` and the branch being pushed. A local branch
    // that is never pushed is not scanned.
    let history = git(&["log", "main", "HEAD", "-p", "--format=%H %an <%ae> | %cn <%ce>%n%B"])?
        .replace(&pinned_source(), "")
        .to_lowercase();
    hits.extend(words.iter().filter(|w| mentions(&history, w)).map(|w| format!("history: {w}")));
    let refs = published_refs(&root()?)?.to_lowercase();
    hits.extend(words.iter().filter(|w| mentions(&refs, w)).map(|w| format!("refs: {w}")));
    for who in git(&["log", "main", "HEAD", "--format=%ae%n%ce"])?.lines() {
        if !who.ends_with("@users.noreply.github.com") {
            hits.push(format!("history: commit address {who}"));
        }
    }
    hits.dedup();
    if hits.is_empty() { Ok(()) } else { Err(Failure::Step(format!("refused words found: {hits:?}"))) }
}

/// Returns the names, and messages, of the refs of the repository at `dir` that a push publishes:
/// `main`, the branch `HEAD` is on, and every tag with its message. A local branch that is never
/// pushed is not among them.
fn published_refs(dir: &Path) -> Result<String, Failure> {
    let mut refs = git_in(dir, &["for-each-ref", "--format=%(refname)%0a%(contents)", "refs/heads/main", "refs/tags"])?;
    // A detached `HEAD` is on no branch: there is no name to add.
    if let Ok(branch) = git_in(dir, &["symbolic-ref", "--quiet", "HEAD"]) {
        refs.push_str(&branch);
    }
    Ok(refs)
}

/// Whether `text` names `word` with no letter either side: `acme-rs` and `acme_core` name `acme`,
/// `acmes` does not.
fn mentions(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        !before.is_some_and(char::is_alphabetic) && !after.is_some_and(char::is_alphabetic)
    })
}

#[cfg(test)]
mod tests {
    use std::{env, fs, path::PathBuf, process};

    use super::{mentions, published_refs};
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
            published_refs(&self.0).expect("the refs").to_lowercase()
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
    fn a_detached_head_adds_no_branch() {
        let repo = Repo::new("detached");
        repo.git(&["switch", "--quiet", "--detach"]);
        assert!(repo.refs().contains("refs/heads/main"));
    }
}
