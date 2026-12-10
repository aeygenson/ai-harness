//! A note from the user for the role a task is working on.
//!
//! A task stays with a role (`Working`) when that role failed twice or was
//! stopped by a limit: it does not wait for a decision, so `harness approve`
//! and `harness reject` refuse it. When the user sees why the role failed
//! (for example an earlier note of theirs named the wrong round), they leave
//! a note here: `role-note.json` in the task's folder, committed, with the
//! round and role it is for. That role's next prompt shows it, on every
//! attempt, until the role's step is accepted; then it is deleted with the
//! step's commit. A newer note replaces the older one. A note for another
//! round or role is ignored.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::RunError;
use crate::git::Repo;
use crate::task::handoff::Role;
use crate::task::saved_runs;
use crate::task::store::{StoreError, TaskStore};
use crate::task::{Stage, TaskState};

/// The note's file, in the task's folder.
const NOTE_FILE: &str = "role-note.json";

/// The longest note, in characters: it goes into every prompt of the role;
/// details belong in a file of the project.
pub const MAX_ROLE_NOTE_CHARS: usize = 20_000;

/// The note as it is saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RoleNote {
    /// The round the note is for.
    round: u32,
    /// The role the note is for.
    role: Role,
    /// The user's words.
    note: String,
}

/// Where the note is saved.
fn note_path(store: &TaskStore) -> PathBuf {
    store.dir().join(NOTE_FILE)
}

/// Saves the user's `note` for the role the task is working on and commits
/// it (only the note's file), so the next run starts with a clean folder.
/// Replaces an earlier note. Returns the role it is for.
///
/// # Errors
/// [`RunError::NotWorking`] when the task waits for the user or is done (a
/// decision carries notes there), [`RunError::BadNote`] for an empty or too
/// long note; then nothing is saved.
pub fn note_for_role(
    repo: &Repo,
    store: &TaskStore,
    state: &TaskState,
    note: &str,
) -> Result<Role, RunError> {
    let Stage::Working(role) = state.stage else {
        return Err(RunError::NotWorking);
    };
    let note = note.trim();
    if note.is_empty() {
        return Err(RunError::BadNote("the note is empty".into()));
    }
    if note.chars().count() > MAX_ROLE_NOTE_CHARS {
        return Err(RunError::BadNote(format!(
            "the note is longer than {MAX_ROLE_NOTE_CHARS} characters; put the details in \
             a file of the project and refer to it"
        )));
    }
    let record = RoleNote {
        round: state.round,
        role,
        note: note.to_string(),
    };
    let path = note_path(store);
    let json = serde_json::to_string_pretty(&record).map_err(|source| StoreError::Json {
        path: path.clone(),
        source,
    })?;
    fs::write(&path, json + "\n").map_err(|source| StoreError::Io {
        path: path.clone(),
        source,
    })?;
    let message = format!(
        "{} round {}: note for the {role}",
        state.task_id, state.round
    );
    repo.commit_paths(&[path.as_path()], &message)?;
    saved_runs::save(repo, store.dir());
    Ok(role)
}

/// The user's note for `role` in the task's current round; `None` without
/// one, or when it is for another round or role, or unreadable.
pub(super) fn read(store: &TaskStore, state: &TaskState, role: Role) -> Option<String> {
    let text = fs::read_to_string(note_path(store)).ok()?;
    let record: RoleNote = serde_json::from_str(&text).ok()?;
    (record.round == state.round && record.role == role).then_some(record.note)
}

/// Deletes the note, if there is one: the step it was for is accepted.
pub(super) fn remove(store: &TaskStore) -> Result<(), StoreError> {
    let path = note_path(store);
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(StoreError::Io { path, source }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::scenario::Workflow;

    fn setup() -> (tempfile::TempDir, Repo, TaskStore, TaskState) {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        fs::create_dir_all(repo.runs_dir()).unwrap();
        let (store, mut state) =
            TaskStore::create(&repo.runs_dir(), "task-001", "Do it.", Workflow::Task, 5).unwrap();
        repo.commit_all("first").unwrap();
        state.round = 2;
        state.stage = Stage::Working(Role::Developer);
        (dir, repo, store, state)
    }

    #[test]
    fn a_note_is_committed_and_read_only_by_its_role_and_round() {
        let (_dir, repo, store, state) = setup();

        let role = note_for_role(&repo, &store, &state, "  It is round 2, not 3.\n").unwrap();

        assert_eq!(role, Role::Developer);
        assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());
        assert_eq!(
            read(&store, &state, Role::Developer).as_deref(),
            Some("It is round 2, not 3.")
        );
        assert_eq!(read(&store, &state, Role::Tester), None);
        let mut later = state.clone();
        later.round = 3;
        assert_eq!(read(&store, &later, Role::Developer), None);
    }

    #[test]
    fn a_newer_note_replaces_the_older_one() {
        let (_dir, repo, store, state) = setup();
        note_for_role(&repo, &store, &state, "first").unwrap();

        note_for_role(&repo, &store, &state, "second").unwrap();

        assert_eq!(
            read(&store, &state, Role::Developer).as_deref(),
            Some("second")
        );
        remove(&store).unwrap();
        assert_eq!(read(&store, &state, Role::Developer), None);
        remove(&store).unwrap();
    }

    #[test]
    fn a_task_that_waits_or_an_empty_note_is_refused() {
        let (_dir, repo, store, mut state) = setup();

        let empty = note_for_role(&repo, &store, &state, " \n").unwrap_err();
        let long = "x".repeat(MAX_ROLE_NOTE_CHARS + 1);
        let too_long = note_for_role(&repo, &store, &state, &long).unwrap_err();
        state.stage = Stage::Done;
        let done = note_for_role(&repo, &store, &state, "late").unwrap_err();

        assert!(matches!(empty, RunError::BadNote(_)), "{empty:?}");
        assert!(matches!(too_long, RunError::BadNote(_)), "{too_long:?}");
        assert!(matches!(done, RunError::NotWorking), "{done:?}");
        assert!(!note_path(&store).exists());
    }
}
