//! A fresh repository that holds one commit of another and nothing after it:
//! the frozen start of a step that `harness eval` runs again.

use std::path::Path;

use super::{GitError, Repo};

/// Git's paths rule for «everything except `.harness/`», the harness's own files.
const OUTSIDE_HARNESS: &str = ":(exclude).harness";

impl Repo {
    /// The hash of the commit before `commit` (its first parent).
    ///
    /// # Errors
    ///
    /// Git failed, for example because `commit` is the first commit.
    pub fn parent_of(&self, commit: &str) -> Result<String, GitError> {
        let parent = self.git(&["rev-parse", "--verify", "--quiet", &format!("{commit}^")])?;
        Ok(parent.trim().to_string())
    }

    /// A new repository in `into` (an empty folder) with `commit` of the
    /// repository in `source` checked out, and only its history: later
    /// commits are not fetched, so an agent in the copy cannot read how the
    /// step really went from git.
    ///
    /// # Errors
    ///
    /// Git failed to make the repository or to fetch the commit.
    pub fn snapshot(source: &Path, commit: &str, into: &Path) -> Result<Self, GitError> {
        // Git runs inside `into`: a relative `source` (the project as `.`)
        // would name the new, empty repository itself.
        let source = std::path::absolute(source).map_err(|e| GitError::Io {
            path: source.to_path_buf(),
            source: e,
        })?;
        let copy = Self::init(into)?;
        let source = source.to_string_lossy();
        // No tags: a tag could point at a later commit.
        copy.git(&["fetch", "-q", "--no-tags", &source, commit])?;
        copy.git(&["reset", "-q", "--hard", "FETCH_HEAD"])?;
        Ok(copy)
    }

    /// Every change outside `.harness/` between `commit` and the commit
    /// checked out, as a unified diff (binary files named only).
    ///
    /// # Errors
    ///
    /// Git failed.
    pub fn diff_since(&self, commit: &str) -> Result<String, GitError> {
        // The user's own git settings must not change the diff.
        self.git(&[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            commit,
            "HEAD",
            "--",
            ".",
            OUTSIDE_HARNESS,
        ])
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn commit(repo: &Repo, file: &str, text: &str) -> String {
        fs::write(repo.root().join(file), text).unwrap();
        repo.commit_all(&format!("add {file}")).unwrap();
        repo.head().unwrap().unwrap()
    }

    #[test]
    fn a_snapshot_has_the_commit_and_nothing_after_it() {
        // Arrange: two commits; the snapshot is of the first.
        let dir = tempfile::tempdir().unwrap();
        let source = Repo::init(dir.path()).unwrap();
        let first = commit(&source, "a.txt", "one\n");
        let second = commit(&source, "b.txt", "two\n");
        let into = tempfile::tempdir().unwrap();

        // Act
        let copy = Repo::snapshot(dir.path(), &first, into.path()).unwrap();

        // Assert: the first commit is there, the later one is not.
        assert_eq!(copy.head().unwrap(), Some(first.clone()));
        assert!(into.path().join("a.txt").is_file());
        assert!(!into.path().join("b.txt").exists());
        assert!(!copy.has_commit(&second));
        assert_eq!(source.parent_of(&second).unwrap(), first);
    }

    #[test]
    fn a_snapshot_of_a_project_given_by_a_relative_path_works() {
        // Arrange: a project inside the working folder of the tests, named
        // relatively, as `harness -C .` names it.
        let dir = tempfile::Builder::new()
            .prefix(".snapshot-test-")
            .tempdir_in(".")
            .unwrap();
        let source = Repo::init(dir.path()).unwrap();
        let first = commit(&source, "a.txt", "one\n");
        let relative = Path::new(dir.path().file_name().unwrap());
        let into = tempfile::tempdir().unwrap();

        // Act
        let copy = Repo::snapshot(relative, &first, into.path()).unwrap();

        // Assert
        assert_eq!(copy.head().unwrap(), Some(first));
    }

    #[test]
    fn the_diff_since_a_commit_leaves_out_the_harness_files() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        let start = commit(&repo, "a.txt", "one\n");
        fs::create_dir_all(dir.path().join(".harness")).unwrap();
        fs::write(dir.path().join(".harness/state.json"), "{}").unwrap();
        commit(&repo, "a.txt", "two\n");

        let diff = repo.diff_since(&start).unwrap();

        assert!(diff.contains("+two"), "{diff}");
        assert!(!diff.contains("state.json"), "{diff}");
    }
}
