//! Comparing a step with and without the fact board (conditions A and D,
//! see [`super::plan::Condition`]): is there a board to compare, and hiding
//! it from the runs that must not have it.

use std::fs;
use std::path::Path;

use super::files::{io_error, remove_dir, to_json, write};
use super::plan::Plan;
use super::EvalError;
use crate::git::Repo;
use crate::task::board::Board;
use crate::task::handoff::Handoff;
use crate::task::store::{StoreError, TaskStore, FAILURES_DIR, LOG_FILE, STOPPED_DIR};

/// Refuses a plan that compares the board when there was nothing on it
/// before the plan's step: both conditions would get the same facts, and
/// the paid runs would only measure noise. `source` is the working folder
/// that holds the task.
///
/// # Errors
///
/// The board is empty there, or the task cannot be read.
pub(super) fn check(plan: &Plan, source: &Path) -> Result<(), EvalError> {
    if !plan.compares_board() {
        return Ok(());
    }
    let (store, state) =
        TaskStore::open(&Repo::open(source)?.runs_dir(), &plan.task).map_err(|e| unreadable(&e))?;
    let steps = store.steps().map_err(|e| unreadable(&e))?;
    // `Path::ends_with` compares whole folder names, on every system.
    let before = steps
        .iter()
        .take_while(|step| !step.dir.ends_with(&plan.step))
        .map(|step| &step.handoff);
    if Board::build(before, &state.restores).is_empty() {
        return Err(EvalError::BadPlan(format!(
            "the fact board was empty before {} of {}, so there is nothing to compare; \
             choose a later step of a task that ran with fact_board = true",
            plan.step, plan.task
        )));
    }
    Ok(())
}

/// Makes `copy`, a run's own copy of the project, ready for an eval of the
/// board. A role may read the files of earlier steps, so without the board
/// (`with_board` false) their board changes are taken out of `handoff.json`.
/// Logs show the board too, also of steps that only read it and of attempts
/// that failed, so every earlier log goes from the copy, in both conditions:
/// the runs must differ in nothing else.
///
/// The copy's git history still has the facts, and so may the notes of a
/// step; a role that searches there could find them.
///
/// # Errors
///
/// The task cannot be read, or a file cannot be changed or committed.
pub fn prepare(copy: &Repo, task: &str, with_board: bool) -> Result<(), EvalError> {
    let (store, _) = TaskStore::open(&copy.runs_dir(), task).map_err(|e| unreadable(&e))?;
    for step in store.steps().map_err(|e| unreadable(&e))? {
        let log = step.dir.join(LOG_FILE);
        if log.exists() {
            fs::remove_file(&log).map_err(|source| io_error(&log, source))?;
        }
        if !with_board && !step.handoff.board.is_empty() {
            let without = Handoff {
                board: vec![],
                ..step.handoff
            };
            write(&step.dir.join("handoff.json"), &to_json(&without)?)?;
        }
    }
    for folder in [FAILURES_DIR, STOPPED_DIR] {
        remove_dir(&store.dir().join(folder))?;
    }
    copy.commit_all("harness eval: earlier steps as the runs may see them")?;
    Ok(())
}

/// The task's own files could not be read.
fn unreadable(error: &StoreError) -> EvalError {
    EvalError::BadPlan(format!("the task cannot be read: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AgentKind;
    use crate::eval::plan::Condition;
    use crate::task::board::BoardChange;
    use crate::task::handoff::{NextStep, Role, Verdict};
    use crate::task::scenario::Workflow;
    use crate::task::DEFAULT_MAX_ROUNDS;

    /// A project with task-001: the architect noted a fact in the first
    /// step, the user approved in the second.
    fn project() -> (tempfile::TempDir, Repo) {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        fs::create_dir_all(repo.runs_dir()).unwrap();
        let (store, mut state) = TaskStore::create(
            &repo.runs_dir(),
            "task-001",
            "Build it",
            Workflow::Task,
            DEFAULT_MAX_ROUNDS,
        )
        .unwrap();
        let architect = Handoff {
            schema_version: 1,
            task_id: "task-001".into(),
            round: 1,
            role: Role::Architect,
            verdict: Verdict::Approved,
            next_role: NextStep::To(Role::Human),
            summary: "designed".into(),
            skills_used: vec![],
            files: vec![],
            issues: vec![],
            answer_to: None,
            board: vec![BoardChange::Add {
                text: "Dates are in UTC.".into(),
                source: "docs/design.md".into(),
            }],
        };
        let human = Handoff {
            role: Role::Human,
            next_role: NextStep::To(Role::Developer),
            board: vec![],
            ..architect.clone()
        };
        let step = store.record(&mut state, &architect, "notes").unwrap();
        store.save_log(&step, "wrote: Dates are in UTC.").unwrap();
        let step = store.record(&mut state, &human, "go on").unwrap();
        // This step changed nothing on the board, but its log shows it.
        store.save_log(&step, "read: Dates are in UTC.").unwrap();
        for save in [TaskStore::save_failure_log, TaskStore::save_stopped_log] {
            save(&store, 1, Role::Architect, "Dates are in UTC.").unwrap();
        }
        repo.commit_all("two steps").unwrap();
        (dir, repo)
    }

    fn plan(step: &str, smaller: Condition) -> Plan {
        let mut plan = Plan::new("task-001", step, AgentKind::Claude, AgentKind::Codex);
        plan.conditions = vec![Condition::A, smaller];
        plan
    }

    #[test]
    fn a_step_with_an_empty_board_has_nothing_to_compare() {
        let (dir, _repo) = project();

        let error = check(&plan("round-01/01-architect", Condition::D), dir.path()).unwrap_err();

        assert!(error.to_string().contains("was empty before"), "{error}");
        // Later steps have the architect's fact; other evals need no board.
        check(&plan("round-01/03-developer", Condition::D), dir.path()).unwrap();
        check(&plan("round-01/01-architect", Condition::C), dir.path()).unwrap();
    }

    #[test]
    fn only_the_runs_without_the_board_lose_the_facts() {
        for with_board in [true, false] {
            let (dir, repo) = project();
            let step = dir
                .path()
                .join(".harness/runs/task-001/round-01/01-architect");

            prepare(&repo, "task-001", with_board).unwrap();

            let text = fs::read_to_string(step.join("handoff.json")).unwrap();
            assert_eq!(text.contains("UTC"), with_board, "{text}");
            assert!(text.contains("designed"), "{text}");
            let (store, _) = TaskStore::open(&repo.runs_dir(), "task-001").unwrap();
            let steps = store.steps().unwrap();
            assert!(steps.iter().all(|step| step.agent_log().is_none()));
            assert!(!store.dir().join(FAILURES_DIR).exists());
            assert!(!store.dir().join(STOPPED_DIR).exists());
            assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());
        }
    }
}
