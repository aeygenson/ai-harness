//! A saved copy of every task's records outside the working folder, in
//! `.git/harness/runs/<task>`, so finished tasks stay visible whichever
//! branch is checked out.
//!
//! The records themselves are still committed to the task's branch as
//! before (approve, reviewers' snapshots and the check for untracked files
//! need them there). But a branch made later from the base branch does not
//! have them, and pull requests may come from clean branches without
//! `.harness`. So after each commit of a task's records the harness also
//! copies them here, and the task list reads this copy for every task that
//! is not in the working folder. Git's own folder is shared by the project
//! folder and the tasks' own folders, git never shows it as a change, and a
//! branch switch never touches it.
//!
//! A task read from here can only be looked at: to change it, its branch
//! must be checked out again. Like the records in the working folder, the
//! copy is only as trustworthy as the agents, which run as the same user.

mod import;

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use harness_platform::lock::{self, Held};

use crate::git::{GitError, Repo};
use crate::task::store::{check_task_id, task_ids, StoreError};
use crate::task::{Stage, TaskState};
use import::import_once;

/// The folder in git's own folder that holds the harness's files (the run
/// lock lives there too).
const HARNESS_GIT_DIR: &str = "harness";

/// The folder in [`HARNESS_GIT_DIR`] with the saved task folders.
const RUNS_DIR: &str = "runs";

/// The lock that lets one program at a time write the saved copies.
const LOCK_FILE: &str = "runs.lock";

/// How long a save waits for another program that writes the copies (the
/// one-time import takes a few seconds). After that the save is skipped; the
/// next one catches up.
const SAVE_PATIENCE: Duration = Duration::from_secs(30);

/// Scratch folder that `git` fills and that is never saved: see `.harness/.gitignore`.
const INBOX_DIR: &str = "inbox";

/// The task's state, copied last: a reader that sees the new state also
/// sees the steps it speaks of.
const STATE_FILE: &str = "state.json";

/// What can go wrong while saving or reading the copies.
#[derive(Debug, thiserror::Error)]
pub enum SavedRunsError {
    /// Git could not say where its folder is, or could not read a branch.
    #[error(transparent)]
    Git(#[from] GitError),
    /// The saved task folders could not be listed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// A file or folder of a copy could not be read or written.
    #[error("cannot copy {path}: {source}")]
    Io {
        /// The file or folder.
        path: PathBuf,
        /// The error from the operating system.
        #[source]
        source: io::Error,
    },
}

/// `.git/harness/runs`: the folder of the saved task folders, shared by the
/// project folder and the tasks' own folders.
pub fn dir(repo: &Repo) -> Result<PathBuf, GitError> {
    Ok(repo.git_common_dir()?.join(HARNESS_GIT_DIR).join(RUNS_DIR))
}

/// The ids of the saved tasks, sorted; none yet is an empty list. The first
/// call in a repository imports the tasks of the old branches ([`import_once`]).
pub fn ids(repo: &Repo) -> Result<Vec<String>, SavedRunsError> {
    let saved = dir(repo)?;
    // A failed import still leaves the copies that are there to list.
    let _not_imported = import_once(repo, &saved);
    Ok(task_ids(&saved)?)
}

/// Is the task folder `saved` a later state of the task than `other`? More
/// steps (and failed or stopped runs) come first, as only these are never
/// deleted from a task; then a pull request and being done, which only
/// change `state.json` and come at the end.
pub fn is_newer(saved: &Path, other: &Path) -> bool {
    progress(saved) > progress(other)
}

/// How far the task in `task` got, for [`is_newer`]: tuples compare their
/// first parts first.
fn progress(task: &Path) -> (usize, bool, bool) {
    let file = task.join(STATE_FILE);
    // Only a plain file is read: a pipe in its place would never answer.
    let state: Option<TaskState> = is_real(&file, false)
        .then(|| fs::read_to_string(&file).ok())
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok());
    let (pull_request, done) = state.map_or((false, false), |state| {
        (state.pull_request.is_some(), state.stage == Stage::Done)
    });
    (step_count(task), pull_request, done)
}

/// The step folders (`round-NN/NN-role`) and the logs in `failures/` and
/// `stopped/` of a task folder.
fn step_count(task: &Path) -> usize {
    let entries = |dir: &Path| -> Vec<PathBuf> {
        fs::read_dir(dir)
            .map_or_default(|found| found.flatten().map(|entry| entry.path()).collect())
    };
    entries(task)
        .iter()
        .map(|path| match path.file_name().and_then(|n| n.to_str()) {
            Some(name) if name.starts_with("round-") => entries(path).len(),
            Some("failures" | "stopped") => entries(path).len(),
            _ => 0,
        })
        .sum()
}

/// Copies the task folder `task_dir` (`.harness/runs/<task>`) into the saved
/// copies, after its records were committed.
///
/// Never fails: the records are safe in git, and the copy only lets other
/// branches see them. A copy that could not be made now is brought up to
/// date by the task's next commit.
pub fn save(repo: &Repo, task_dir: &Path) {
    // The id comes from the task's own files, which an agent could change:
    // only a real task id and a real folder (not a link) are copied.
    let Some(task) = task_dir.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    if check_task_id(task).is_err() || !is_real(task_dir, true) {
        return;
    }
    let Ok(saved) = dir(repo) else {
        return;
    };
    if prepare(&saved).is_err() {
        return;
    }
    let Ok(Some(_held)) = hold(&saved, LOCK_FILE, SAVE_PATIENCE) else {
        return;
    };
    let copy = saved.join(task);
    // A folder carried over from an older commit never replaces a newer copy.
    if is_newer(&copy, task_dir) {
        return;
    }
    let _not_saved = sync(task_dir, &copy);
}

/// Takes the lock `name` next to the saved copies in `saved`, waiting up to
/// `patience`; `None` when another program holds it. Call [`prepare`] first.
fn hold(saved: &Path, name: &str, patience: Duration) -> Result<Option<Held>, SavedRunsError> {
    let path = saved.with_file_name(name);
    // A link in place of the lock file would make the lock open another file.
    if fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        remove_entry(&path)?;
    }
    lock::try_hold_for(&path, patience).map_err(|e| io_error(&path, e))
}

/// Makes `.git/harness` and the folder of the copies real folders.
fn prepare(saved: &Path) -> Result<(), SavedRunsError> {
    if let Some(harness) = saved.parent() {
        make_dir(harness)?;
    }
    make_dir(saved)
}

/// Copies the new and changed files of `from` into `to`. Only plain files
/// are copied (a link could point anywhere), `inbox/` is left out. Nothing
/// is deleted from `to`: records are only ever added, and a stale folder
/// must never wipe out newer steps.
fn sync(from: &Path, to: &Path) -> Result<(), SavedRunsError> {
    make_dir(to)?;
    sync_folder(from, to, true)?;
    let state = from.join(STATE_FILE);
    if is_real(&state, false) {
        copy_file(&state, &to.join(STATE_FILE))?;
    }
    Ok(())
}

/// One folder of [`sync`]. In the task's top folder (`top`), `inbox/` is
/// left out and `state.json` is left for [`sync`] to copy last.
fn sync_folder(from: &Path, to: &Path, top: bool) -> Result<(), SavedRunsError> {
    for entry in fs::read_dir(from).map_err(|e| io_error(from, e))? {
        let entry = entry.map_err(|e| io_error(from, e))?;
        let name = entry.file_name();
        if top && (name == INBOX_DIR || name == STATE_FILE) {
            continue;
        }
        let source = entry.path();
        let target = to.join(&name);
        // `file_type` looks at a link itself, not where it points.
        let kind = entry.file_type().map_err(|e| io_error(&source, e))?;
        if kind.is_dir() {
            make_dir(&target)?;
            sync_folder(&source, &target, false)?;
        } else if kind.is_file() && needs_copy(&source, &target) {
            copy_file(&source, &target)?;
        }
    }
    Ok(())
}

/// Is `path` a real folder (`folder`) or plain file, not a link or a pipe?
fn is_real(path: &Path, folder: bool) -> bool {
    // `symlink_metadata` looks at a link itself, not where it points.
    fs::symlink_metadata(path).is_ok_and(|meta| {
        if folder {
            meta.is_dir()
        } else {
            meta.is_file()
        }
    })
}

/// Makes `dir` a real folder. A link or a file in its place (only someone
/// else could have put it there) is removed first, so nothing is ever
/// written through a link to another place.
fn make_dir(dir: &Path) -> Result<(), SavedRunsError> {
    // `symlink_metadata` looks at a link itself: a link is never `is_dir`.
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => return Ok(()),
        Ok(_) => remove_entry(dir)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_error(dir, error)),
    }
    fs::create_dir(dir).map_err(|e| io_error(dir, e))
}

/// Removes a file or link (on Windows a link to a folder is removed as a
/// folder); a missing one is fine.
fn remove_entry(path: &Path) -> Result<(), SavedRunsError> {
    match fs::remove_file(path).or_else(|_not_a_file| fs::remove_dir(path)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(io_error(path, error)),
        _ => Ok(()),
    }
}

/// Is the copy `target` missing, not a plain file, or different from
/// `source` in size or time? Copies get the time of their file, so a copy
/// changed by someone else is replaced too.
fn needs_copy(source: &Path, target: &Path) -> bool {
    let (Ok(from), Ok(to)) = (fs::metadata(source), fs::symlink_metadata(target)) else {
        return true;
    };
    match (from.modified(), to.modified()) {
        (Ok(changed), Ok(copied)) => !to.is_file() || from.len() != to.len() || changed != copied,
        // A system without file times: copy to be safe.
        _ => true,
    }
}

/// Copies one file through a new temporary file and a rename, so a reader
/// never sees half of it, and nothing is written through a link: the
/// temporary file must be new, and a rename replaces a link itself.
fn copy_file(source: &Path, target: &Path) -> Result<(), SavedRunsError> {
    let mut tmp = target.as_os_str().to_os_string();
    tmp.push(".copying");
    let tmp = PathBuf::from(tmp);
    remove_entry(&tmp)?;
    let mut input = File::open(source).map_err(|e| io_error(source, e))?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| io_error(&tmp, e))?;
    io::copy(&mut input, &mut output).map_err(|e| io_error(&tmp, e))?;
    if let Ok(changed) = input.metadata().and_then(|meta| meta.modified()) {
        output
            .set_modified(changed)
            .map_err(|e| io_error(&tmp, e))?;
    }
    // Closed before the rename: Windows cannot rename an open file.
    drop(output);
    fs::rename(&tmp, target).map_err(|e| io_error(target, e))
}

fn io_error(path: &Path, source: io::Error) -> SavedRunsError {
    SavedRunsError::Io {
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> (tempfile::TempDir, Repo) {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        fs::write(dir.path().join("README.md"), "hello\n").unwrap();
        repo.commit_all("first").unwrap();
        (dir, repo)
    }

    /// A task folder with a state, a description and one step.
    fn add_task(repo: &Repo, id: &str, state: &str) -> PathBuf {
        let task = repo.runs_dir().join(id);
        fs::create_dir_all(task.join("round-01/01-architect")).unwrap();
        fs::write(task.join("state.json"), state).unwrap();
        fs::write(task.join("task.md"), "do it").unwrap();
        fs::write(task.join("round-01/01-architect/notes.md"), "notes").unwrap();
        task
    }

    #[test]
    fn a_saved_task_is_found_after_its_folder_is_gone() {
        let (_dir, repo) = project();
        let task = add_task(&repo, "task-001", "{}");

        save(&repo, &task);
        fs::remove_dir_all(&task).unwrap();

        assert_eq!(ids(&repo).unwrap(), ["task-001"]);
        let saved = dir(&repo).unwrap().join("task-001");
        assert_eq!(
            fs::read_to_string(saved.join("round-01/01-architect/notes.md")).unwrap(),
            "notes"
        );
        assert!(saved.starts_with(repo.git_common_dir().unwrap()));
    }

    #[test]
    fn saving_again_brings_the_copy_up_to_date() {
        let (_dir, repo) = project();
        let task = add_task(&repo, "task-001", "{\"stage\":1}");
        fs::create_dir_all(task.join("round-01/02-developer")).unwrap();
        save(&repo, &task);

        fs::write(task.join("state.json"), "{\"stage\":22}").unwrap();
        fs::create_dir_all(task.join("inbox")).unwrap();
        fs::write(task.join("inbox/handoff.json"), "scratch").unwrap();
        save(&repo, &task);

        let saved = dir(&repo).unwrap().join("task-001");
        assert_eq!(
            fs::read_to_string(saved.join("state.json")).unwrap(),
            "{\"stage\":22}"
        );
        assert!(saved.join("round-01/02-developer").is_dir());
        assert!(!saved.join("inbox").exists());

        // A copy changed by someone else (same size) is put back.
        let notes = saved.join("round-01/01-architect/notes.md");
        fs::write(&notes, "forge").unwrap();
        save(&repo, &task);
        assert_eq!(fs::read_to_string(&notes).unwrap(), "notes");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_planted_in_the_copies_is_never_written_through() {
        use std::os::unix::fs::symlink;
        let (temp, repo) = project();
        let task = add_task(&repo, "task-001", "{}");
        let elsewhere = temp.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        fs::write(elsewhere.join("keep.txt"), "mine").unwrap();
        let victim = temp.path().join("victim.txt");
        fs::write(&victim, "mine").unwrap();
        let saved = dir(&repo).unwrap();
        fs::create_dir_all(saved.join("task-001")).unwrap();
        symlink(&elsewhere, saved.join("task-001/round-01")).unwrap();
        symlink(&victim, saved.join("task-001/state.json.copying")).unwrap();

        save(&repo, &task);

        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 1);
        assert_eq!(
            fs::read_to_string(elsewhere.join("keep.txt")).unwrap(),
            "mine"
        );
        assert_eq!(fs::read_to_string(&victim).unwrap(), "mine");
        let notes = saved.join("task-001/round-01/01-architect/notes.md");
        assert_eq!(fs::read_to_string(notes).unwrap(), "notes");
        assert_eq!(
            fs::read_to_string(saved.join("task-001/state.json")).unwrap(),
            "{}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_task_folder_is_not_followed() {
        let (temp, repo) = project();
        let task = add_task(&repo, "task-001", "{}");
        let secret = temp.path().join("secret.txt");
        fs::write(&secret, "key").unwrap();
        std::os::unix::fs::symlink(&secret, task.join("round-01/leak.txt")).unwrap();

        save(&repo, &task);

        let saved = dir(&repo).unwrap().join("task-001/round-01/leak.txt");
        assert!(!saved.exists() && fs::symlink_metadata(&saved).is_err());
    }

    #[test]
    fn tasks_on_old_branches_are_imported_once_from_their_newest_branch() {
        let (_dir, repo) = project();
        let base = repo.current_branch().unwrap().unwrap();
        repo.create_branch("qf1-a").unwrap();
        let task = add_task(&repo, "time-1", "{\"old\":true}");
        repo.commit_all("time-1 design").unwrap();
        repo.create_branch("qf1-b").unwrap();
        fs::create_dir_all(task.join("round-01/02-developer")).unwrap();
        fs::write(task.join("round-01/02-developer/notes.md"), "built").unwrap();
        fs::write(task.join("state.json"), "{\"done\":true}").unwrap();
        repo.commit_all("time-1 done").unwrap();
        repo.switch_branch(&base).unwrap();

        import_once(&repo, &dir(&repo).unwrap()).unwrap();

        let saved = dir(&repo).unwrap().join("time-1");
        assert_eq!(
            fs::read_to_string(saved.join("state.json")).unwrap(),
            "{\"done\":true}"
        );
        assert!(saved.join("round-01/02-developer/notes.md").is_file());
        assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());
        assert_eq!(ids(&repo).unwrap(), ["time-1"]);

        // Once only: a task deleted from the copies is not read again.
        fs::remove_dir_all(&saved).unwrap();
        import_once(&repo, &dir(&repo).unwrap()).unwrap();
        assert!(!saved.exists());
    }

    #[test]
    fn on_a_tie_the_branch_with_the_newest_commit_is_imported() {
        let (_dir, repo) = project();
        let base = repo.current_branch().unwrap().unwrap();
        // `a-old` sorts first by name but has the older commit.
        repo.create_branch("z/new").unwrap();
        add_task(&repo, "pct-1", "{\"pr\":null}");
        repo.commit_all("pct-1").unwrap();
        repo.create_branch("a-old").unwrap();
        // Set the commit time apart: both commits may fall in one second.
        let task = repo.runs_dir().join("pct-1");
        repo.switch_branch("z/new").unwrap();
        fs::write(task.join("state.json"), "{\"pr\":7777}").unwrap();
        commit_later(&repo, "pct-1 pull request");
        repo.switch_branch(&base).unwrap();

        import_once(&repo, &dir(&repo).unwrap()).unwrap();

        let saved = dir(&repo).unwrap().join("pct-1/state.json");
        assert_eq!(fs::read_to_string(saved).unwrap(), "{\"pr\":7777}");
    }

    /// Commits everything with a commit time a minute in the future.
    fn commit_later(repo: &Repo, message: &str) {
        let later = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 60;
        let status = std::process::Command::new("git")
            .current_dir(repo.root())
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qam",
                message,
            ])
            .env("GIT_COMMITTER_DATE", format!("{later} +0000"))
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn a_folder_whose_name_is_not_a_task_id_is_never_copied() {
        let (temp, repo) = project();
        let home = temp.path().join("Home");
        fs::create_dir(&home).unwrap();
        fs::write(home.join("state.json"), "{}").unwrap();

        save(&repo, &home);

        assert_eq!(ids(&repo).unwrap(), Vec::<String>::new());
        assert!(!dir(&repo).unwrap().join("Home").exists());
    }

    #[test]
    fn an_older_folder_never_replaces_a_newer_copy() {
        let (_dir, repo) = project();
        let done = r#"{"task_id":"t","workflow":"task","stage":"done","round":1,"max_rounds":5,"pull_request":{"number":7,"url":"https://github.com/l/a/pull/7"}}"#;
        let task = add_task(&repo, "task-001", done);
        save(&repo, &task);
        let saved = dir(&repo).unwrap().join("task-001");
        let stale = r#"{"task_id":"t","workflow":"task","stage":{"working":"developer"},"round":1,"max_rounds":5}"#;
        fs::write(task.join("state.json"), stale).unwrap();

        assert!(is_newer(&saved, &task));
        save(&repo, &task);

        assert_eq!(fs::read_to_string(saved.join("state.json")).unwrap(), done);
    }

    #[test]
    fn a_saved_task_is_not_replaced_by_an_import() {
        let (_dir, repo) = project();
        let task = add_task(&repo, "task-001", "{\"from\":\"branch\"}");
        repo.commit_all("task").unwrap();
        fs::write(task.join("state.json"), "{\"from\":\"save\"}").unwrap();
        save(&repo, &task);

        import_once(&repo, &dir(&repo).unwrap()).unwrap();

        let saved = dir(&repo).unwrap().join("task-001/state.json");
        assert_eq!(fs::read_to_string(saved).unwrap(), "{\"from\":\"save\"}");
    }
}
