//! Saving tasks to disk, so the harness can stop and continue later.
//!
//! One task lives in its own folder:
//!
//! ```text
//! runs/task-001/
//!   task.md              the task description
//!   state.json           the current TaskState
//!   round-01/
//!     01-architect/      handoff.json, notes.md, agent.log, manifest.json
//!     02-human/
//!     03-developer/
//!   round-02/
//!     01-developer/
//!   inbox/               scratch folder where an agent writes its result
//!   failures/            logs of failed attempts, and patches of their changes
//!   stopped/             logs of runs the user stopped («Stop now»)
//! ```
//!
//! Step folders are numbered because the same role can work twice in one round
//! (for example the tester asks the user for help and then continues).
//! Nothing is ever overwritten.

mod files;
mod ids;

pub use ids::{following_task_id, next_task_id, task_ids};

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::task::handoff::{Handoff, Role};
use crate::task::manifest::{Manifest, MANIFEST_FILE};
use crate::task::pull_request::PullRequest;
use crate::task::scenario::Workflow;
use crate::task::{Stage, TaskState, TransitionError};
use files::{
    create_dir, io_error, read_handoff, read_json, read_notes, sorted_subdirs, to_json,
    write_json_new, write_new, write_new_bytes,
};
pub(crate) use ids::check_task_id;
use ids::parse_failure;

const STATE_FILE: &str = "state.json";
const TASK_FILE: &str = "task.md";
const HANDOFF_FILE: &str = "handoff.json";
const NOTES_FILE: &str = "notes.md";
const INBOX_DIR: &str = "inbox";
pub(crate) const LOG_FILE: &str = "agent.log";
pub(crate) const FAILURES_DIR: &str = "failures";
pub(crate) const STOPPED_DIR: &str = "stopped";

/// What can go wrong while saving or reading a task's files.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The task id has characters other than lowercase letters, digits and `-`.
    #[error("task id {0:?} may only contain lowercase letters, digits and '-'")]
    InvalidTaskId(String),
    /// A task with this id already has a folder.
    #[error("task {0} already exists")]
    TaskExists(String),
    /// Reading or writing a file or folder failed.
    #[error("cannot access {path}: {source}")]
    Io {
        /// The file or folder that could not be used.
        path: PathBuf,
        /// The error from the operating system.
        #[source]
        source: io::Error,
    },
    /// A JSON file could not be read or written in the expected format.
    #[error("{path} is not valid JSON for this file: {source}")]
    Json {
        /// The JSON file.
        path: PathBuf,
        /// What exactly did not match.
        #[source]
        source: serde_json::Error,
    },
    /// The handoff broke a rule of the task, so it was not saved.
    #[error("handoff refused: {0}")]
    Refused(#[from] TransitionError),
}

/// One saved step: a role's (or the user's) handoff with its notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// For example `runs/task-001/round-02/03-tester`.
    pub dir: PathBuf,
    /// The handoff the role (or the user) wrote, read from `handoff.json`.
    pub handoff: Handoff,
    /// The text of `notes.md`; empty if the file is missing.
    pub notes: String,
}

impl Step {
    /// What the agent printed in this step (`agent.log`); `None` if there is
    /// no log, as for the user's decisions.
    pub fn agent_log(&self) -> Option<String> {
        fs::read_to_string(self.dir.join(LOG_FILE)).ok()
    }
}

/// Access to one task's folder.
#[derive(Debug)]
pub struct TaskStore {
    dir: PathBuf,
}

impl TaskStore {
    /// Creates the folder for a new task that follows `workflow` and saves its first state.
    pub fn create(
        runs_dir: &Path,
        task_id: &str,
        description: &str,
        workflow: Workflow,
        max_rounds: u32,
    ) -> Result<(Self, TaskState), StoreError> {
        Self::check_new(runs_dir, task_id)?;
        let dir = runs_dir.join(task_id);
        create_dir(&dir)?;

        let store = Self { dir };
        let state = TaskState::new(task_id, workflow, max_rounds);
        write_new(&store.dir.join(TASK_FILE), description)?;
        store.save_state(&state)?;
        Ok((store, state))
    }

    /// Can a new task get this id: is it safe as a folder name and still free?
    pub fn check_new(runs_dir: &Path, task_id: &str) -> Result<(), StoreError> {
        check_task_id(task_id)?;
        if runs_dir.join(task_id).exists() {
            return Err(StoreError::TaskExists(task_id.to_string()));
        }
        Ok(())
    }

    /// Opens an existing task and reads where it stopped.
    pub fn open(runs_dir: &Path, task_id: &str) -> Result<(Self, TaskState), StoreError> {
        check_task_id(task_id)?;
        let store = Self {
            dir: runs_dir.join(task_id),
        };
        let state = read_json(&store.dir.join(STATE_FILE))?;
        Ok((store, state))
    }

    /// Checks a handoff, saves it with its notes, and moves the task forward.
    ///
    /// If anything fails, `state` is left unchanged.
    pub fn record(
        &self,
        state: &mut TaskState,
        handoff: &Handoff,
        notes: &str,
    ) -> Result<PathBuf, StoreError> {
        // Try the move on a copy first, so a refused handoff changes nothing.
        let mut next = state.clone();
        next.apply(handoff)?;

        // The handoff belongs to the round it was written in (before any `round += 1`).
        let step_dir = self.new_step_dir(state.round, handoff.role)?;
        write_json_new(&step_dir.join(HANDOFF_FILE), handoff)?;
        write_new(&step_dir.join(NOTES_FILE), notes)?;
        self.save_state(&next)?;

        *state = next;
        Ok(step_dir)
    }

    /// Saves what the agent printed next to its handoff, as `agent.log`.
    pub fn save_log(&self, step_dir: &Path, log: &str) -> Result<(), StoreError> {
        write_new(&step_dir.join(LOG_FILE), log)
    }

    /// Saves `manifest` as `manifest.json` in `step_dir` (see [`crate::task::manifest`]).
    pub fn save_manifest(&self, step_dir: &Path, manifest: &Manifest) -> Result<(), StoreError> {
        let path = step_dir.join(MANIFEST_FILE);
        let json = serde_json::to_string_pretty(manifest).map_err(|source| StoreError::Json {
            path: path.clone(),
            source,
        })?;
        write_new(&path, &(json + "\n"))
    }

    /// Saves the log of a failed attempt as `failures/round-01-architect-1.log`,
    /// so the user can see what went wrong. Returns the file's path.
    pub fn save_failure_log(
        &self,
        round: u32,
        role: Role,
        log: &str,
    ) -> Result<PathBuf, StoreError> {
        self.save_numbered_log(FAILURES_DIR, round, role, log)
    }

    /// Saves the changes of the failed attempt whose log is `log` (from
    /// [`TaskStore::save_failure_log`]) as a patch next to it, with the same
    /// name: `failures/round-01-developer-1.patch`. Returns the patch's path.
    pub fn save_failure_patch(&self, log: &Path, patch: &[u8]) -> Result<PathBuf, StoreError> {
        let saved = log.with_extension("patch");
        write_new_bytes(&saved, patch)?;
        Ok(saved)
    }

    /// Saves the log of a run the user stopped («Stop now») as
    /// `stopped/round-01-developer-1.log`. Not in `failures/`: the agent did
    /// not fail, so it is not counted as a failed attempt. Returns the path.
    pub fn save_stopped_log(
        &self,
        round: u32,
        role: Role,
        log: &str,
    ) -> Result<PathBuf, StoreError> {
        self.save_numbered_log(STOPPED_DIR, round, role, log)
    }

    /// Saves `log` in the folder `folder` of the task with the next free number.
    fn save_numbered_log(
        &self,
        folder: &str,
        round: u32,
        role: Role,
        log: &str,
    ) -> Result<PathBuf, StoreError> {
        let dir = self.dir.join(folder);
        if !dir.exists() {
            create_dir(&dir)?;
        }
        let prefix = format!("round-{round:02}-{}-", role.as_str());
        let mut attempt = 1;
        loop {
            let path = dir.join(format!("{prefix}{attempt}.log"));
            if !path.exists() {
                write_new(&path, log)?;
                return Ok(path);
            }
            attempt += 1;
        }
    }

    /// The task description written by the user (`task.md`).
    pub fn description(&self) -> Result<String, StoreError> {
        let path = self.description_file();
        fs::read_to_string(&path).map_err(|e| io_error(&path, e))
    }

    /// Where the task description is (`task.md`).
    pub(super) fn description_file(&self) -> PathBuf {
        self.dir.join(TASK_FILE)
    }

    /// Empties the inbox and returns its path. An agent writes its
    /// `handoff.json` and `notes.md` there; nothing in it is kept as history.
    pub fn prepare_inbox(&self) -> Result<PathBuf, StoreError> {
        let inbox = self.dir.join(INBOX_DIR);
        if inbox.exists() {
            fs::remove_dir_all(&inbox).map_err(|e| io_error(&inbox, e))?;
        }
        create_dir(&inbox)?;
        Ok(inbox)
    }

    /// Reads what the agent left in the inbox. Missing notes are allowed, a missing
    /// or invalid handoff is not.
    pub fn read_inbox(&self) -> Result<(Handoff, String), StoreError> {
        let inbox = self.dir.join(INBOX_DIR);
        let handoff = read_handoff(&inbox.join(HANDOFF_FILE))?;
        let notes = read_notes(&inbox.join(NOTES_FILE));
        Ok((handoff, notes))
    }

    /// All saved handoffs, in the order they happened.
    pub fn history(&self) -> Result<Vec<Handoff>, StoreError> {
        Ok(self.steps()?.into_iter().map(|step| step.handoff).collect())
    }

    /// All saved steps with their folders and notes, in the order they happened.
    pub fn steps(&self) -> Result<Vec<Step>, StoreError> {
        let mut steps = Vec::new();
        let rounds = sorted_subdirs(&self.dir)?.into_iter().filter(|dir| {
            dir.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("round-"))
        });
        for round_dir in rounds {
            for step_dir in sorted_subdirs(&round_dir)? {
                let handoff = read_handoff(&step_dir.join(HANDOFF_FILE))?;
                let notes = read_notes(&step_dir.join(NOTES_FILE));
                steps.push(Step {
                    dir: step_dir,
                    handoff,
                    notes,
                });
            }
        }
        Ok(steps)
    }

    /// Remembers the pull request the finished task became, in `state.json`.
    pub fn save_pull_request(
        &self,
        state: &mut TaskState,
        pull_request: PullRequest,
    ) -> Result<(), StoreError> {
        let mut next = state.clone();
        next.pull_request = Some(pull_request);
        self.save_state(&next)?;
        *state = next;
        Ok(())
    }

    /// Gives the task `extra` more rounds and saves the new limit in `state.json`.
    pub fn add_rounds(&self, state: &mut TaskState, extra: u32) -> Result<(), StoreError> {
        let mut next = state.clone();
        next.add_rounds(extra);
        self.save_state(&next)?;
        *state = next;
        Ok(())
    }

    /// The task's folder, for example `runs/task-001`.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The task's `state.json`.
    pub fn state_file(&self) -> PathBuf {
        self.dir.join(STATE_FILE)
    }

    /// Moves the task to `stage` without a handoff and saves it in
    /// `state.json`. Only for the harness's own moves: the user's stop buttons
    /// and «Continue» after them (see `orchestrator::manual`).
    pub fn save_stage(&self, state: &mut TaskState, new_stage: Stage) -> Result<(), StoreError> {
        let mut next = state.clone();
        next.stage = new_stage;
        self.save_state(&next)?;
        *state = next;
        Ok(())
    }

    /// The failed attempts saved by `save_failure_log`, as (round, role), in order.
    /// Files with other names are skipped.
    pub fn failures(&self) -> Result<Vec<(u32, Role)>, StoreError> {
        let dir = self.dir.join(FAILURES_DIR);
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut names = Vec::new();
        for entry in fs::read_dir(&dir).map_err(|e| io_error(&dir, e))? {
            let entry = entry.map_err(|e| io_error(&dir, e))?;
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        names.sort();
        Ok(names
            .iter()
            .filter_map(|name| parse_failure(name))
            .collect())
    }

    /// The roles and texts of the failed attempts' logs, in the same order
    /// as [`TaskStore::failures`]. A log that cannot be read is skipped.
    pub fn failure_logs(&self) -> Result<Vec<(Role, String)>, StoreError> {
        let dir = self.dir.join(FAILURES_DIR);
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut paths = Vec::new();
        for entry in fs::read_dir(&dir).map_err(|e| io_error(&dir, e))? {
            paths.push(entry.map_err(|e| io_error(&dir, e))?.path());
        }
        paths.sort();
        Ok(paths
            .iter()
            .filter_map(|path| {
                let (_, role) = parse_failure(&path.file_name()?.to_string_lossy())?;
                // An agent may print bytes that are not UTF-8; keep the rest.
                let bytes = fs::read(path).ok()?;
                Some((role, String::from_utf8_lossy(&bytes).into_owned()))
            })
            .collect())
    }

    /// Creates the next numbered step folder, e.g. `round-02/03-tester`.
    fn new_step_dir(&self, round: u32, role: Role) -> Result<PathBuf, StoreError> {
        let round_dir = self.dir.join(format!("round-{round:02}"));
        if !round_dir.exists() {
            create_dir(&round_dir)?;
        }
        let step = sorted_subdirs(&round_dir)?.len() + 1;
        let step_dir = round_dir.join(format!("{step:02}-{}", role.as_str()));
        create_dir(&step_dir)?;
        Ok(step_dir)
    }

    /// Saves the state safely: write a temporary file, then rename it.
    /// A rename is atomic, so a crash never leaves a half-written `state.json`.
    pub(super) fn save_state(&self, state: &TaskState) -> Result<(), StoreError> {
        let path = self.dir.join(STATE_FILE);
        let tmp = self.dir.join("state.json.tmp");
        fs::write(&tmp, to_json(&tmp, state)?).map_err(|e| io_error(&tmp, e))?;
        fs::rename(&tmp, &path).map_err(|e| io_error(&path, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::handoff::{Issue, NextStep, Severity, Verdict};
    use crate::task::{WaitReason, DEFAULT_MAX_ROUNDS};

    fn handoff(role: Role, round: u32, verdict: Verdict, next: NextStep) -> Handoff {
        let issues = if verdict == Verdict::Rejected {
            vec![Issue {
                severity: Severity::High,
                location: None,
                description: "something is wrong".into(),
            }]
        } else {
            vec![]
        };
        Handoff {
            schema_version: 1,
            task_id: "task-001".into(),
            round,
            role,
            verdict,
            next_role: next,
            summary: format!("{role:?} finished"),
            skills_used: vec![],
            files: vec![],
            issues,
            answer_to: None,
            board: vec![],
        }
    }

    fn new_task(runs: &Path) -> (TaskStore, TaskState) {
        TaskStore::create(
            runs,
            "task-001",
            "Build a parser",
            Workflow::Task,
            DEFAULT_MAX_ROUNDS,
        )
        .unwrap()
    }

    #[test]
    fn create_writes_task_and_state_files() {
        let runs = tempfile::tempdir().unwrap();
        let (store, _) = new_task(runs.path());
        let description = fs::read_to_string(store.dir().join("task.md")).unwrap();
        assert_eq!(description, "Build a parser");
        assert!(store.dir().join("state.json").exists());
    }

    #[test]
    fn added_rounds_are_saved_in_the_state_file() {
        let runs = tempfile::tempdir().unwrap();
        let (store, mut state) = new_task(runs.path());

        store.add_rounds(&mut state, 5).unwrap();

        let (_, reopened) = TaskStore::open(runs.path(), "task-001").unwrap();
        assert_eq!(state.max_rounds, DEFAULT_MAX_ROUNDS + 5);
        assert_eq!(reopened, state);
    }

    #[test]
    fn cannot_create_the_same_task_twice() {
        let runs = tempfile::tempdir().unwrap();
        new_task(runs.path());
        let err =
            TaskStore::create(runs.path(), "task-001", "again", Workflow::Task, 5).unwrap_err();
        assert!(matches!(err, StoreError::TaskExists(_)));
    }

    #[test]
    fn refuses_unsafe_task_ids() {
        let runs = tempfile::tempdir().unwrap();
        for bad in ["", "../escape", "Task 1", "a/b"] {
            let err = TaskStore::create(runs.path(), bad, "x", Workflow::Task, 5).unwrap_err();
            assert!(matches!(err, StoreError::InvalidTaskId(_)), "{bad:?}");
        }
    }

    #[test]
    fn record_saves_handoff_and_notes_in_a_step_folder() {
        let runs = tempfile::tempdir().unwrap();
        let (store, mut state) = new_task(runs.path());
        let h = handoff(
            Role::Architect,
            1,
            Verdict::Approved,
            NextStep::To(Role::Human),
        );

        let step_dir = store.record(&mut state, &h, "Design is ready.").unwrap();

        assert!(step_dir.ends_with("round-01/01-architect"));
        let saved: Handoff = read_json(&step_dir.join("handoff.json")).unwrap();
        assert_eq!(saved, h);
        assert_eq!(
            fs::read_to_string(step_dir.join("notes.md")).unwrap(),
            "Design is ready."
        );
    }

    #[test]
    fn saved_steps_are_read_back_safe_to_show() {
        let runs = tempfile::tempdir().unwrap();
        let (store, mut state) = new_task(runs.path());
        let mut h = handoff(
            Role::Architect,
            1,
            Verdict::Approved,
            NextStep::To(Role::Human),
        );
        h.summary = "Ready\u{1b}[2J.".to_string();

        store
            .record(&mut state, &h, "Notes\u{1b}]0;title\u{7} here.")
            .unwrap();

        let steps = store.steps().unwrap();
        assert_eq!(steps[0].handoff.summary, "Ready.");
        assert_eq!(steps[0].notes, "Notes here.");
    }

    #[test]
    fn the_next_task_id_follows_the_highest() {
        let runs = tempfile::tempdir().unwrap();
        assert_eq!(next_task_id(runs.path()).unwrap(), "task-001");
        new_task(runs.path());
        TaskStore::create(runs.path(), "task-009", "x", Workflow::Task, 5).unwrap();
        TaskStore::create(runs.path(), "csv-parser", "x", Workflow::Task, 5).unwrap();
        assert_eq!(next_task_id(runs.path()).unwrap(), "task-010");
    }

    #[test]
    fn failures_and_task_ids_are_listed() {
        let runs = tempfile::tempdir().unwrap();
        assert_eq!(
            task_ids(&runs.path().join("missing")).unwrap(),
            Vec::<String>::new()
        );
        let (store, _) = new_task(runs.path());
        TaskStore::create(runs.path(), "task-002", "x", Workflow::Task, 5).unwrap();
        fs::create_dir(runs.path().join("not-a-task")).unwrap();
        assert_eq!(task_ids(runs.path()).unwrap(), ["task-001", "task-002"]);

        assert_eq!(store.failures().unwrap(), Vec::<(u32, Role)>::new());
        store.save_failure_log(1, Role::Architect, "boom").unwrap();
        store.save_failure_log(2, Role::Tester, "boom").unwrap();
        store.save_failure_log(1, Role::Architect, "again").unwrap();
        fs::write(store.dir().join("failures/notes.txt"), "").unwrap();
        let log = store.dir().join("failures/round-01-architect-1.log");
        let patch = store.save_failure_patch(&log, b"diff").unwrap();
        assert!(patch.ends_with("failures/round-01-architect-1.patch"));
        assert_eq!(
            store.failures().unwrap(),
            [
                (1, Role::Architect),
                (1, Role::Architect),
                (2, Role::Tester)
            ]
        );
    }

    #[test]
    fn continues_after_a_restart() {
        let runs = tempfile::tempdir().unwrap();
        {
            let (store, mut state) = new_task(runs.path());
            let h = handoff(
                Role::Architect,
                1,
                Verdict::Approved,
                NextStep::To(Role::Human),
            );
            store.record(&mut state, &h, "").unwrap();
        } // the store is dropped here, as if the program stopped

        let (_, state) = TaskStore::open(runs.path(), "task-001").unwrap();
        assert_eq!(
            state.stage,
            Stage::WaitingForHuman(WaitReason::ApproveDesign)
        );
    }

    #[test]
    fn a_refused_handoff_changes_nothing_on_disk() {
        let runs = tempfile::tempdir().unwrap();
        let (store, mut state) = new_task(runs.path());
        let before = state.clone();
        // The developer may not work before the architect.
        let h = handoff(
            Role::Developer,
            1,
            Verdict::Approved,
            NextStep::To(Role::Tester),
        );

        let err = store.record(&mut state, &h, "").unwrap_err();

        assert!(matches!(err, StoreError::Refused(_)));
        assert_eq!(state, before);
        assert!(!store.dir().join("round-01").exists());
        let (_, on_disk) = TaskStore::open(runs.path(), "task-001").unwrap();
        assert_eq!(on_disk, before);
    }

    #[test]
    fn a_rejection_is_saved_in_the_round_it_happened() {
        let runs = tempfile::tempdir().unwrap();
        let (store, mut state) = new_task(runs.path());
        state.stage = Stage::Working(Role::Tester);
        let h = handoff(
            Role::Tester,
            1,
            Verdict::Rejected,
            NextStep::To(Role::Developer),
        );

        let step_dir = store.record(&mut state, &h, "").unwrap();

        assert!(step_dir.ends_with("round-01/01-tester"));
        assert_eq!(state.round, 2);
    }

    #[test]
    fn same_role_twice_in_a_round_gets_two_folders() {
        let runs = tempfile::tempdir().unwrap();
        let (store, mut state) = new_task(runs.path());
        state.stage = Stage::Working(Role::Tester);
        let steps = [
            handoff(
                Role::Tester,
                1,
                Verdict::NeedsHuman,
                NextStep::To(Role::Human),
            ),
            handoff(
                Role::Human,
                1,
                Verdict::Approved,
                NextStep::To(Role::Tester),
            ),
            handoff(
                Role::Tester,
                1,
                Verdict::Approved,
                NextStep::To(Role::Security),
            ),
        ];
        for h in &steps {
            store.record(&mut state, h, "").unwrap();
        }
        let round_dir = store.dir().join("round-01");
        assert!(round_dir.join("01-tester").exists());
        assert!(round_dir.join("02-human").exists());
        assert!(round_dir.join("03-tester").exists());
    }

    #[test]
    fn history_returns_every_handoff_in_order() {
        let runs = tempfile::tempdir().unwrap();
        let (store, mut state) = new_task(runs.path());
        let steps = [
            handoff(
                Role::Architect,
                1,
                Verdict::Approved,
                NextStep::To(Role::Human),
            ),
            handoff(
                Role::Human,
                1,
                Verdict::Approved,
                NextStep::To(Role::Developer),
            ),
            handoff(
                Role::Developer,
                1,
                Verdict::Approved,
                NextStep::To(Role::Architect),
            ),
            handoff(
                Role::Architect,
                1,
                Verdict::Rejected,
                NextStep::To(Role::Developer),
            ),
            handoff(
                Role::Developer,
                2,
                Verdict::Approved,
                NextStep::To(Role::Architect),
            ),
        ];
        for (i, h) in steps.iter().enumerate() {
            store.record(&mut state, h, &format!("notes {i}")).unwrap();
        }
        assert_eq!(store.history().unwrap(), steps);

        let saved = store.steps().unwrap();
        assert_eq!(saved.len(), 5);
        assert!(saved[3].dir.ends_with("round-01/04-architect"));
        assert_eq!(saved[3].notes, "notes 3");
        assert_eq!(saved[4].handoff, steps[4]);
    }
}
