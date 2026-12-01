//! The server's tool `note_for_role`: the user's note for the role a task is
//! with (for example after it failed twice), like `harness note`. A task
//! that waits for the user takes notes with its decision (`decide`) instead.

use std::path::Path;

use harness_core::task::orchestrator;

use super::decisions::{in_task_folder, open_seen, Seen, VIA_MCP};

/// `note_for_role`: saves `note` for the role `task` is with, where the agent saw it.
pub(super) fn note_for_role(
    root: &Path,
    task: &str,
    seen: Seen<'_>,
    note: &str,
) -> Result<String, String> {
    // Checked here: the line added below would make an empty note look full.
    if note.trim().is_empty() {
        return Err("the note is empty".into());
    }
    in_task_folder(root, task, |repo, _lock| {
        let (store, state) = open_seen(&repo, task, seen)?;
        let note = format!("{}\n\n{VIA_MCP}", note.trim());
        let role =
            orchestrator::note_for_role(&repo, &store, &state, &note).map_err(|e| e.to_string())?;
        Ok(format!(
            "Saved: the {role} of {task} reads the note in its next run. Start the roles \
             with start_run."
        ))
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use harness_core::git::{Repo, HARNESS_DIR};
    use harness_core::task::handoff::Role;
    use harness_core::task::store::TaskStore;
    use harness_core::task::Stage;

    use super::*;

    /// A git project with `task-001`, with the developer.
    fn with_the_developer() -> (tempfile::TempDir, Repo) {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        let harness_dir = dir.path().join(HARNESS_DIR);
        fs::create_dir_all(&harness_dir).unwrap();
        fs::write(harness_dir.join("harness.toml"), "max_rounds = 5\n").unwrap();
        repo.commit_all("settings").unwrap();
        super::super::actions::create_task(dir.path(), None, "Build a parser", false).unwrap();
        let (store, mut state) = TaskStore::open(&repo.runs_dir(), "task-001").unwrap();
        store
            .save_stage(&mut state, Stage::Working(Role::Developer))
            .unwrap();
        repo.commit_all("stage").unwrap();
        (dir, repo)
    }

    fn seen(stage: &str) -> Seen<'_> {
        Seen { steps: 0, stage }
    }

    #[test]
    fn a_note_for_the_working_role_is_saved_marked_as_through_mcp() {
        let (dir, repo) = with_the_developer();

        let answer = note_for_role(
            dir.path(),
            "task-001",
            seen("working: developer"),
            "Round 2",
        )
        .unwrap();

        assert!(answer.contains("the developer of task-001"), "{answer}");
        let saved = fs::read_to_string(repo.runs_dir().join("task-001/role-note.json")).unwrap();
        assert!(saved.contains("Round 2"), "{saved}");
        assert!(saved.contains("MCP"), "{saved}");
        assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());
    }

    #[test]
    fn a_note_is_refused_when_the_task_moved_on_or_is_empty() {
        let (dir, repo) = with_the_developer();

        let moved = note_for_role(dir.path(), "task-001", seen("working: tester"), "Hi");
        let empty = note_for_role(dir.path(), "task-001", seen("working: developer"), " ");

        assert!(moved.unwrap_err().contains("has moved on"));
        assert_eq!(empty.unwrap_err(), "the note is empty");
        assert!(!repo.runs_dir().join("task-001/role-note.json").exists());
    }
}
