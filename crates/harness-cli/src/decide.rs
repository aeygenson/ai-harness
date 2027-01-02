//! `harness approve` and `harness reject`: the user's decision on a task,
//! which can first bring the code back to an earlier step (`--restore`);
//! `harness rethink`; and `harness note` for the role a task is with.

use std::path::{Path, PathBuf};

use anyhow::{bail, Result};
use harness_core::task::handoff::{NextStep, Role, Verdict};
use harness_core::task::orchestrator::{self, HumanDecision};
use harness_core::task::run_lock::RunLock;
use harness_core::task::store::TaskStore;
use harness_core::task::{Stage, WaitReason, DEFAULT_MAX_ROUNDS};

use crate::tasks::enter_task;
use crate::waiting::ci_change_waiting;
use crate::{open_repo, open_task};

/// The user's decision as `harness approve` and `harness reject` take it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Decision<'a> {
    pub(crate) verdict: Verdict,
    /// Who continues; `None` lets the task's stage choose.
    pub(crate) to: Option<NextStep>,
    pub(crate) notes: &'a str,
    /// `reject --restore`: a step of the task such as `round-01/01-architect`
    /// whose code the project gets back first.
    pub(crate) restore: Option<&'a str>,
}

/// `harness approve` / `harness reject`: writes the user's decision as a handoff
/// from the role `human`. Without `--to`, approved work goes where the task's
/// workflow says (a design goes to the developer), a result waiting for the
/// user's acceptance is finished, approved changes to CI settings go on where
/// they were going (refused ones go back to the developer), and a role that asked for help gets the
/// task back. With `--restore` the code outside `.harness/` is first made as
/// it was after that step, with its own commit.
pub(crate) fn decide(project: &Path, task_id: &str, decision: Decision<'_>) -> Result<()> {
    let Decision {
        verdict,
        to,
        notes,
        restore,
    } = decision;
    let repo = open_repo(project)?;
    let mut lock = RunLock::hold(&repo)?;
    lock.set_task(task_id)?;
    // The user's decision is a commit too: it goes on the task's branch, in its folder.
    let repo = enter_task(&repo, task_id)?;
    let (store, mut state) = open_task(&repo, task_id)?;
    // A task still with a role (it failed twice, or a limit stopped it) takes
    // no decision; a note reaches that role instead.
    if let Stage::Working(role) = state.stage {
        bail!(
            "{task_id} is with the {role}, not waiting for a decision; leave the {role} a \
             note for its next run with:\n  harness note {task_id} \"...\""
        );
    }
    // Rejecting starts a new round, and recorded unfinished work belongs to
    // this one: it could not be continued any more.
    if verdict == Verdict::Rejected && !orchestrator::unfinished_left(&repo, &store)?.is_empty() {
        bail!(
            "{task_id} has unfinished work in the folder; give your note to the role \
             that continues it with:\n  harness approve {task_id} --notes \"...\""
        );
    }
    let next = match to {
        Some(next) => next,
        None => match state.stage {
            Stage::WaitingForHuman(WaitReason::ApproveDesign) => {
                NextStep::To(state.workflow.after_approval())
            }
            Stage::WaitingForHuman(WaitReason::AcceptResult) => NextStep::Done,
            // Accepting the new approach: the architect rewrites the design along it.
            Stage::WaitingForHuman(WaitReason::ApproveNewApproach) => NextStep::To(Role::Architect),
            Stage::WaitingForHuman(
                WaitReason::RoleAskedForHelp(role) | WaitReason::StoppedByUser(role),
            ) => NextStep::To(role),
            // Only the developer can take a refused change back.
            Stage::WaitingForHuman(WaitReason::ApproveCiChange(_))
                if verdict == Verdict::Rejected =>
            {
                NextStep::To(Role::Developer)
            }
            Stage::WaitingForHuman(WaitReason::ApproveCiChange(next)) => next,
            Stage::WaitingForHuman(WaitReason::RoundLimitReached)
            | Stage::Working(_)
            | Stage::Done => bail!("say who continues with --to <role|done>"),
        },
    };
    let restore_to = restore
        .map(|step| step_dir(&store, task_id, step))
        .transpose()?;
    // At the round limit a role sent on without more rounds would stop again
    // after its first step, so the task gets as many rounds as a new task, like
    // «more rounds» in the TUI and `decide` over MCP. Saved first, so the
    // decision's commit carries it.
    let at_limit = state.stage == Stage::WaitingForHuman(WaitReason::RoundLimitReached);
    if at_limit && next != NextStep::Done {
        store.add_rounds(&mut state, DEFAULT_MAX_ROUNDS)?;
    }
    orchestrator::record_human_decision(
        &repo,
        &store,
        &mut state,
        HumanDecision {
            verdict,
            next,
            notes,
            restore_to: restore_to.as_deref(),
        },
    )?;
    if let Some(step) = restore {
        println!("The code outside .harness/ is as after {step}; the history is kept.");
    }
    if at_limit && next != NextStep::Done {
        println!(
            "{task_id} gets {DEFAULT_MAX_ROUNDS} more rounds: now round {} of {}.",
            state.round, state.max_rounds
        );
    }
    if let Some(text) = ci_change_waiting(&state) {
        println!("Saved, but one approval is needed before {task_id} goes on.\n{text}");
    } else if state.stage == Stage::Done {
        println!("Saved. {task_id} is done.");
    } else {
        println!("Saved. Next: harness run {task_id}");
    }
    Ok(())
}

/// `harness rethink`: the user asks the architect of a waiting task to stop
/// patching and propose another approach (see `harness_core::task::rethink`).
pub(crate) fn rethink(project: &Path, task_id: &str, notes: &str) -> Result<()> {
    let repo = open_repo(project)?;
    let mut lock = RunLock::hold(&repo)?;
    lock.set_task(task_id)?;
    let repo = enter_task(&repo, task_id)?;
    let (store, mut state) = open_task(&repo, task_id)?;
    orchestrator::ask_for_rethink(&repo, &store, &mut state, notes)?;
    println!("Saved. The architect rethinks the approach next: harness run {task_id}");
    Ok(())
}

/// `harness note`: a note for the role the task is with, read by that
/// role's next run (see `harness_core::task::orchestrator::note_for_role`).
pub(crate) fn note(project: &Path, task_id: &str, note: &str) -> Result<()> {
    let repo = open_repo(project)?;
    let mut lock = RunLock::hold(&repo)?;
    lock.set_task(task_id)?;
    let repo = enter_task(&repo, task_id)?;
    let (store, state) = open_task(&repo, task_id)?;
    let role = orchestrator::note_for_role(&repo, &store, &state, note)?;
    println!("Saved. The {role} reads the note in its next run: harness run {task_id}");
    Ok(())
}

/// The folder of `step` (`round-01/01-architect`) in the task; an error that
/// lists the task's steps when there is no such step.
fn step_dir(store: &TaskStore, task_id: &str, step: &str) -> Result<PathBuf> {
    let steps = store.steps()?;
    let names: Vec<String> = steps.iter().map(|s| step_name(store, &s.dir)).collect();
    match names.iter().position(|name| name == step) {
        Some(index) => Ok(steps[index].dir.clone()),
        None => bail!(
            "{task_id} has no step {step:?}; its steps are: {}",
            names.join(", ")
        ),
    }
}

/// A step's folder as `harness status` and `--restore` name it:
/// `round-01/01-architect`, with `/` on every system.
pub(crate) fn step_name(store: &TaskStore, dir: &Path) -> String {
    let relative = dir.strip_prefix(store.dir()).unwrap_or(dir);
    harness_platform::path::slashed(relative)
}

#[cfg(test)]
mod tests {
    use harness_core::git::Repo;

    use super::*;
    use crate::{init, new_task};

    #[test]
    fn a_task_with_a_role_takes_a_note_not_a_decision() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        init(dir.path()).unwrap();
        // A new task is with the architect.
        new_task(dir.path(), "task-001", "Build a parser", false).unwrap();
        let approve = Decision {
            verdict: Verdict::Approved,
            to: Some(NextStep::To(Role::Developer)),
            notes: "go",
            restore: None,
        };

        let refused = decide(dir.path(), "task-001", approve).unwrap_err();
        note(dir.path(), "task-001", "Keep it small.").unwrap();

        assert!(
            refused.to_string().contains("harness note task-001"),
            "{refused}"
        );
        assert!(repo.runs_dir().join("task-001/role-note.json").exists());
        assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());
    }

    /// `task-001` with a committed workflow that waits for the user's approval.
    fn ci_waiting(dir: &Path) -> Repo {
        let repo = Repo::init(dir).unwrap();
        init(dir).unwrap();
        new_task(dir, "task-001", "Build a parser", false).unwrap();
        std::fs::create_dir_all(dir.join(".github/workflows")).unwrap();
        std::fs::write(dir.join(".github/workflows/ci.yml"), "on: push\n").unwrap();
        let (store, mut state) = open_task(&repo, "task-001").unwrap();
        let reason = WaitReason::ApproveCiChange(NextStep::To(Role::Architect));
        store
            .save_stage(&mut state, Stage::WaitingForHuman(reason))
            .unwrap();
        repo.commit_all("ci changed").unwrap();
        repo
    }

    #[test]
    fn ci_changes_go_on_when_approved_and_back_to_the_developer_when_rejected() {
        for (verdict, role) in [
            (Verdict::Approved, Role::Architect),
            (Verdict::Rejected, Role::Developer),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let repo = ci_waiting(dir.path());
            let decision = Decision {
                verdict,
                to: None,
                notes: "",
                restore: None,
            };

            decide(dir.path(), "task-001", decision).unwrap();

            let (_, state) = open_task(&repo, "task-001").unwrap();
            assert_eq!(state.stage, Stage::Working(role));
            let approved = state.ci_review.approved_commit.is_some();
            assert_eq!(approved, verdict == Verdict::Approved);
        }
    }
}
