//! The one-time import of task records that were committed before the
//! saved copies existed: they live only on the branches they were made on.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::Path;
use std::process;
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use super::{hold, io_error, prepare, sync, SavedRunsError, LOCK_FILE, SAVE_PATIENCE};
use crate::git::{Repo, HARNESS_DIR};
use crate::task::store::{check_task_id, task_ids};

/// The mark in `.git/harness` that the old branches were read once. Next to
/// the saved folders, not among them, so it is never taken for a task.
const IMPORTED_MARK: &str = "runs-imported";

/// How long the import lets go of the copies' lock between two tasks: more
/// than the 50 ms a waiting save sleeps between tries.
const PAUSE_BETWEEN_TASKS: Duration = Duration::from_millis(120);

/// The lock of the import itself: one program imports, the others skip it.
const IMPORT_LOCK: &str = "runs-import.lock";

/// The start of the scratch names, which are not task ids (they start with
/// `.`), so a half-written import is never listed as a task.
const SCRATCH_PREFIX: &str = ".import-";

/// The first time it runs in a repository: copies every task found on a
/// local branch, and not saved yet, into the saved copies. When several
/// branches have the task, the one with the most of its files is taken
/// (records are only ever added), and on a tie the one that changed it last.
/// Later calls only check the mark. While another program imports, this one
/// skips it and tries again next time.
///
/// Reads branches with git without checking them out, so the working folder
/// and git's index are not touched. The copies' lock is taken one task at a
/// time, so a running role's save waits for one task at most.
/// `saved` is the folder of the saved copies, [`super::dir`].
pub(super) fn import_once(repo: &Repo, saved: &Path) -> Result<(), SavedRunsError> {
    let Some(harness) = saved.parent() else {
        return Ok(());
    };
    let mark = harness.join(IMPORTED_MARK);
    // `symlink_metadata`: even a link (maybe to nowhere) counts as the mark.
    let marked = || fs::symlink_metadata(&mark).is_ok();
    if marked() {
        return Ok(());
    }
    prepare(saved)?;
    let Some(_importing) = hold(saved, IMPORT_LOCK, Duration::ZERO)? else {
        return Ok(());
    };
    // Another program may have finished the import meanwhile.
    if marked() {
        return Ok(());
    }
    remove_scratch(saved)?;
    for (task, branch) in newest_copies(repo, &task_ids(saved)?)? {
        // Busy that long: the mark is not written, the next call goes on.
        let Some(held) = hold(saved, LOCK_FILE, SAVE_PATIENCE)? else {
            return Ok(());
        };
        // A run may have saved the task while this one read the branches.
        if !saved.join(&task).exists() {
            // One task that cannot be read is no reason to miss the others,
            // or to read every branch again next time.
            let _skipped = import_task(repo, &branch, &task, saved);
        }
        drop(held);
        // A running task's save tries the lock every 50 ms: this pause lets
        // it in between two tasks instead of waiting for the whole import.
        thread::sleep(PAUSE_BETWEEN_TASKS);
    }
    // `create_new` never writes through a link.
    File::create_new(&mark).map_err(|e| io_error(&mark, e))?;
    Ok(())
}

/// For each task that is not in `have`: the local branch with the most files
/// of it, and on a tie the one whose last commit there is the newest.
fn newest_copies(repo: &Repo, have: &[String]) -> Result<BTreeMap<String, String>, SavedRunsError> {
    let mut found: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
    for branch in repo.local_branches()? {
        // A branch git cannot read (a broken ref) is skipped, not fatal:
        // otherwise every later call would read all branches again.
        let Ok(tasks) = repo.task_files_on(&branch) else {
            continue;
        };
        for (task, files) in tasks {
            if !have.contains(&task) && check_task_id(&task).is_ok() {
                found.entry(task).or_default().push((files, branch.clone()));
            }
        }
    }
    let mut chosen = BTreeMap::new();
    for (task, copies) in found {
        let most = copies
            .iter()
            .map(|(files, _)| *files)
            .max()
            .unwrap_or_default();
        let folder = format!("{HARNESS_DIR}/runs/{task}");
        // Only ties ask git for times: one `git log` per branch.
        let newest = copies
            .into_iter()
            .filter(|(files, _)| *files == most)
            .max_by_key(|(_, branch)| repo.last_change_on(branch, &folder));
        if let Some((_, branch)) = newest {
            chosen.insert(task, branch);
        }
    }
    Ok(chosen)
}

/// Removes scratch folders and files a crashed import left behind.
fn remove_scratch(saved: &Path) -> Result<(), SavedRunsError> {
    for entry in fs::read_dir(saved)
        .map_err(|e| io_error(saved, e))?
        .flatten()
    {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with(SCRATCH_PREFIX)
        {
            continue;
        }
        let path = entry.path();
        // `file_type` looks at a link itself: a link is removed, not followed.
        let removed = match entry.file_type() {
            Ok(kind) if kind.is_dir() => fs::remove_dir_all(&path),
            _ => fs::remove_file(&path),
        };
        removed.map_err(|e| io_error(&path, e))?;
    }
    Ok(())
}

/// Writes `task` from `branch` into a scratch folder and copies it into
/// `saved` the usual way (only plain files), then deletes the scratch folder.
fn import_task(repo: &Repo, branch: &str, task: &str, saved: &Path) -> Result<(), SavedRunsError> {
    // The process id keeps the names this program's own.
    let id = process::id();
    let scratch = saved.join(format!("{SCRATCH_PREFIX}{id}-{task}"));
    let index = saved.join(format!("{SCRATCH_PREFIX}{id}-{task}.index"));
    // A new folder: anything already in its place is someone else's.
    fs::create_dir(&scratch).map_err(|e| io_error(&scratch, e))?;
    let exported = repo
        .export_task(branch, task, &scratch, &index)
        .map_err(SavedRunsError::from)
        .and_then(|()| {
            commit_times(repo, branch, task, &scratch);
            sync(&scratch, &saved.join(task))
        });
    let removed = fs::remove_dir_all(&scratch);
    exported?;
    removed.map_err(|e| io_error(&scratch, e))
}

/// Gives each exported file of `task` in `folder` the time of the commit on
/// `branch` that added it, so the task list shows when the task and its
/// steps happened, not when they were imported. A file without a time keeps
/// the import's time.
fn commit_times(repo: &Repo, branch: &str, task: &str, folder: &Path) {
    let prefix = format!("{HARNESS_DIR}/runs/{task}/");
    let revision = format!("refs/heads/{branch}");
    // Newest commits first: the oldest time of a file is set last and stays.
    for (path, seconds) in repo.added_times_on(&revision, &prefix) {
        let Some(inside) = path.strip_prefix(&prefix) else {
            continue;
        };
        let file = folder.join(inside);
        // Only plain files: opening a committed link would open where it
        // points, and a pipe would never open at all.
        if !fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file()) {
            continue;
        }
        if let Ok(file) = File::options().write(true).open(&file) {
            let _no_time = file.set_modified(UNIX_EPOCH + Duration::from_secs(seconds));
        }
    }
}
