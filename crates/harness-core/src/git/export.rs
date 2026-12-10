//! Reading the harness's files from other branches without checking them out:
//! the task records that only live on old task branches.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use super::{GitError, Repo, HARNESS_DIR};

impl Repo {
    /// Every local branch, also those with `/` in their name.
    pub fn local_branches(&self) -> Result<Vec<String>, GitError> {
        // `refs/heads/` without `*` matches the whole tree below it.
        let out = self.git(&[
            "for-each-ref",
            "--format=%(refname:lstrip=2)",
            "refs/heads/",
        ])?;
        Ok(out.lines().map(str::to_string).collect())
    }

    /// The time (seconds since 1970) of the last commit on the local branch
    /// `branch` that changed `path`; `None` when none did or git failed.
    pub fn last_change_on(&self, branch: &str, path: &str) -> Option<u64> {
        let reference = format!("refs/heads/{branch}");
        let out = self
            .git_literal(&["log", "-1", "--format=%ct", &reference, "--", path])
            .ok()?;
        out.trim().parse().ok()
    }

    /// How many files each task folder in `.harness/runs` has on the local
    /// branch `branch`. Only folders with a `state.json` are counted: the
    /// rest are not tasks.
    pub fn task_files_on(&self, branch: &str) -> Result<BTreeMap<String, usize>, GitError> {
        let reference = format!("refs/heads/{branch}");
        let runs = format!("{HARNESS_DIR}/runs/");
        // `-r` lists the files of every sub-folder; the paths start with
        // `runs`. `-z` ends each path with a zero byte and never puts other
        // names (with letters outside ASCII) in quotes.
        // No password prompt if a partial clone has to fetch the tree.
        let out = self.run(
            &["ls-tree", "-r", "-z", "--name-only", &reference, &runs],
            &[("GIT_TERMINAL_PROMPT", "0")],
        )?;
        let mut files: BTreeMap<String, usize> = BTreeMap::new();
        let mut with_state = Vec::new();
        for path in out.split('\0') {
            let Some((task, rest)) = path.strip_prefix(&runs).and_then(|p| p.split_once('/'))
            else {
                continue;
            };
            *files.entry(task.to_string()).or_default() += 1;
            if rest == "state.json" {
                with_state.push(task.to_string());
            }
        }
        files.retain(|task, _| with_state.contains(task));
        Ok(files)
    }

    /// Writes the files of `.harness/runs/<task>` as they are on the local
    /// branch `branch` into `into` (an empty folder), without touching the
    /// working folder or git's own index. `index` is a scratch file for git's
    /// list of files; it is deleted afterwards.
    pub fn export_task(
        &self,
        branch: &str,
        task: &str,
        into: &Path,
        index: &Path,
    ) -> Result<(), GitError> {
        let tree = format!("refs/heads/{branch}:{HARNESS_DIR}/runs/{task}");
        // Git runs in the project folder: relative paths would point there.
        let absolute = |path: &Path| {
            std::path::absolute(path).map_err(|source| GitError::Io {
                path: path.to_path_buf(),
                source,
            })
        };
        let index = absolute(index)?;
        let into = absolute(into)?;
        let index_text = index.to_string_lossy().into_owned();
        // A scratch index: `read-tree` fills it with the folder's files and
        // `checkout-index` writes them under the prefix. The real index and
        // the working folder stay as they are.
        // A partial clone may fetch missing files: it must never stop to
        // ask for a password in the middle of the task list.
        let env = [
            ("GIT_INDEX_FILE", index_text.as_str()),
            ("GIT_TERMINAL_PROMPT", "0"),
        ];
        let result = self.run(&["read-tree", &tree], &env).and_then(|_| {
            // The prefix is put in front of each path as text, so it ends with `/`.
            let prefix = format!("--prefix={}/", into.to_string_lossy());
            self.run(&["checkout-index", "-a", "-f", &prefix], &env)
        });
        // The scratch index may be missing if `read-tree` failed early.
        let _missing = fs::remove_file(&index);
        result.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_with_tasks() -> (tempfile::TempDir, Repo) {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        let runs = dir.path().join(".harness/runs");
        fs::create_dir_all(runs.join("task-001/round-01/01-architect")).unwrap();
        fs::write(runs.join("task-001/state.json"), "{}").unwrap();
        fs::write(runs.join("task-001/round-01/01-architect/notes.md"), "n").unwrap();
        // Not a task: no state.json.
        fs::create_dir_all(runs.join("loose")).unwrap();
        fs::write(runs.join("loose/file.txt"), "x").unwrap();
        repo.commit_all("records").unwrap();
        (dir, repo)
    }

    #[test]
    fn branches_with_a_slash_are_listed_and_their_changes_dated() {
        let (_dir, repo) = repo_with_tasks();
        repo.create_branch("lisa/qf1-time1").unwrap();

        let branches = repo.local_branches().unwrap();
        let changed = repo.last_change_on("lisa/qf1-time1", ".harness/runs/task-001");
        let never = repo.last_change_on("lisa/qf1-time1", ".harness/runs/task-404");

        assert!(branches.iter().any(|name| name == "lisa/qf1-time1"));
        assert!(changed.is_some_and(|time| time > 0));
        assert_eq!(never, None);
    }

    #[test]
    fn the_task_folders_of_a_branch_are_counted_without_a_checkout() {
        let (_dir, repo) = repo_with_tasks();
        let branch = repo.current_branch().unwrap().unwrap();

        let files = repo.task_files_on(&branch).unwrap();

        assert_eq!(
            files.into_iter().collect::<Vec<_>>(),
            [("task-001".to_string(), 2)]
        );
    }

    #[test]
    fn a_task_folder_is_written_elsewhere_and_the_project_stays_as_it_is() {
        let (dir, repo) = repo_with_tasks();
        let branch = repo.current_branch().unwrap().unwrap();
        let out = tempfile::tempdir().unwrap();
        let into = out.path().join("task-001");
        let index = out.path().join("scratch.index");

        repo.export_task(&branch, "task-001", &into, &index)
            .unwrap();

        assert_eq!(fs::read_to_string(into.join("state.json")).unwrap(), "{}");
        assert!(into.join("round-01/01-architect/notes.md").is_file());
        assert!(!index.exists());
        assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());
        assert!(dir
            .path()
            .join(".harness/runs/task-001/state.json")
            .is_file());
    }

    #[test]
    fn a_missing_task_is_an_error_and_leaves_no_scratch_index() {
        let (_dir, repo) = repo_with_tasks();
        let branch = repo.current_branch().unwrap().unwrap();
        let out = tempfile::tempdir().unwrap();
        let index = out.path().join("scratch.index");

        let error = repo
            .export_task(&branch, "task-404", &out.path().join("x"), &index)
            .unwrap_err();

        assert!(matches!(error, GitError::Failed { .. }), "{error}");
        assert!(!index.exists());
    }
}
