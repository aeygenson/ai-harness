//! The user's decisions, saved as a handoff with role `human`.

use std::path::{Path, PathBuf};

use super::restore::step_label;
use super::{commit_message, RunError};
use crate::git::Repo;
use crate::task::board::Restore;
use crate::task::ci_review::{hold_for_approval, Version};
use crate::task::handoff::{Handoff, NextStep, Role, Verdict, MAX_TEXT_CHARS};
use crate::task::rethink::DEFAULT_RETHINK_NOTE;
use crate::task::routes::ArchitectJob;
use crate::task::saved_runs;
use crate::task::store::{Step, StoreError, TaskStore};
use crate::task::{Stage, TaskState, WaitReason, DEFAULT_MAX_ROUNDS};
use crate::text::safe_line;

/// What the user decided on a waiting task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HumanDecision<'a> {
    /// Approve, send back or answer.
    pub verdict: Verdict,
    /// Who continues, or `Done`.
    pub next: NextStep,
    /// The user's notes for the next role; the first line is the summary.
    pub notes: &'a str,
    /// First make the code as it was after this step (its folder in
    /// `runs/`), with its own commit; `None` leaves the code as it is.
    pub restore_to: Option<&'a Path>,
}

/// The user asks the architect to rethink the approach of a task that waits
/// for them (see [`crate::task::rethink`]), with `notes` for the architect.
///
/// Saved like any decision of the user. Where the user has not accepted
/// the work (a design, a result, a new approach) it is a rejection, as
/// sending that work to a role is in the TUI; at the round limit the task
/// first gets the rounds a new task gets, so the answer can go on.
///
/// # Errors
/// As [`record_human_decision`]: a task that does not wait for the user
/// refuses it and nothing changes. A rejection is refused
/// ([`RunError::UnfinishedWork`]) while a stopped role's unfinished work is
/// still in the folder: a new round could not continue it.
pub fn ask_for_rethink(
    repo: &Repo,
    store: &TaskStore,
    state: &mut TaskState,
    notes: &str,
) -> Result<PathBuf, RunError> {
    let Stage::WaitingForHuman(reason) = state.stage else {
        return Err(RunError::NotWaiting);
    };
    let verdict = match reason {
        WaitReason::ApproveDesign
        | WaitReason::AcceptResult
        | WaitReason::ApproveNewApproach
        | WaitReason::ApproveCiChange(_) => Verdict::Rejected,
        WaitReason::RoleAskedForHelp(_)
        | WaitReason::RoundLimitReached
        | WaitReason::StoppedByUser(_) => Verdict::Approved,
    };
    if verdict == Verdict::Rejected {
        let files = super::changes::unfinished_left(repo, store)?;
        if !files.is_empty() {
            return Err(RunError::UnfinishedWork { files });
        }
    }
    if reason == WaitReason::RoundLimitReached {
        // Saved first, so the decision's commit carries it (as «more rounds»).
        store.add_rounds(state, DEFAULT_MAX_ROUNDS)?;
    }
    let notes = if notes.trim().is_empty() {
        DEFAULT_RETHINK_NOTE
    } else {
        notes
    };
    // The user's decision to the architect keeps a rethink job (see
    // `TaskState::next_architect_job`). If the decision is refused before
    // it is saved, the stage is unchanged and the old job comes back.
    let old_job = state.architect_job;
    let waiting = state.stage;
    state.architect_job = ArchitectJob::Rethink;
    let decision = HumanDecision {
        verdict,
        next: NextStep::To(Role::Architect),
        notes,
        restore_to: None,
    };
    let result = record_human_decision(repo, store, state, decision);
    if result.is_err() && state.stage == waiting {
        state.architect_job = old_job;
    }
    result
}

/// The user's decision (approve the design, send work back, answer a question),
/// saved like any other handoff with role `human`.
///
/// With `restore_to`, the code is first restored to that step (see
/// `restore.rs`) and the notes say so to the next role.
///
/// Finishing the task is refused ([`RunError::UnfinishedWork`]) while the
/// unfinished work a limit or «Stop now» left is still uncommitted: it
/// would be left behind in the folder of a finished task.
///
/// Approving changes to CI settings that wait for the user covers them as they
/// are now. A decision elsewhere that finishes the task, or sends the work on
/// past the developer, while such changes are not approved is saved, but the
/// task then waits for that approval first (see [`crate::task::ci_review`]).
pub fn record_human_decision(
    repo: &Repo,
    store: &TaskStore,
    state: &mut TaskState,
    decision: HumanDecision<'_>,
) -> Result<PathBuf, RunError> {
    let HumanDecision {
        verdict,
        next,
        notes,
        restore_to,
    } = decision;
    if next == NextStep::Done {
        let files = super::changes::unfinished_left(repo, store)?;
        if !files.is_empty() {
            return Err(RunError::UnfinishedWork { files });
        }
    }
    // A refusal replaces the decision it held up, so only an approval carries it on.
    let held = match verdict {
        Verdict::Approved => held_decision(store, state)?,
        Verdict::Rejected | Verdict::NeedsHuman => None,
    };
    // The summary is the first line of the user's own notes.
    let summary = notes
        .lines()
        .next()
        .filter(|line| !line.trim().is_empty())
        .unwrap_or("The user's decision")
        .to_string();
    let summary = match &held {
        Some(held) => with_held_summary(summary, &held.handoff.summary),
        None => summary,
    };
    let issues = if verdict == Verdict::Rejected {
        vec![crate::task::handoff::Issue {
            severity: crate::task::handoff::Severity::Medium,
            location: None,
            description: summary.clone(),
        }]
    } else {
        vec![]
    };
    let handoff = Handoff {
        schema_version: crate::task::handoff::SCHEMA_VERSION,
        task_id: state.task_id.clone(),
        round: state.round,
        role: Role::Human,
        verdict,
        next_role: next,
        summary,
        skills_used: vec![],
        files: vec![],
        issues,
        answer_to: None,
        board: vec![],
    };
    let notes = match &held {
        Some(held) => format!("{notes}\n\n{BEFORE_APPROVAL}\n\n{}", held.notes),
        None => notes.to_string(),
    };
    let notes = notes.as_str();
    let old_restores = state.restores.clone();
    let old_ci_review = state.ci_review.clone();
    // Read before the code is restored: only what the user saw is approved,
    // not the older CI settings a restore may bring back.
    let on_ci_change = matches!(
        state.stage,
        Stage::WaitingForHuman(WaitReason::ApproveCiChange(_))
    );
    let approved_ci = if on_ci_change && verdict == Verdict::Approved {
        repo.head()?
    } else {
        None
    };
    let notes = match restore_to {
        Some(step_dir) => {
            // Check the decision on a copy first: a refused one (a wrong
            // route, a task that does not wait for the user) must not leave
            // a restored-code commit behind.
            state.clone().apply(&handoff).map_err(StoreError::from)?;
            let restore = restore_of(store, step_dir)?;
            let restored = super::restore::restore_code(repo, state, step_dir)?;
            if restored.changed {
                state.restores.extend(restore);
            }
            let line = restored.note;
            if notes.trim().is_empty() {
                line
            } else {
                format!("{}\n\n{line}", notes.trim_end())
            }
        }
        None => notes.to_string(),
    };
    let notes = notes.as_str();
    if let Some(commit) = approved_ci {
        state.ci_review.approved_commit = Some(commit);
    }
    let step_dir = match store.record(state, &handoff, notes) {
        Ok(step_dir) => step_dir,
        Err(e) => {
            // A refused decision leaves the state as it was.
            state.restores = old_restores;
            state.ci_review = old_ci_review;
            return Err(e.into());
        }
    };
    // A refused CI change goes where the user sent it, without the same question again.
    if !(on_ci_change && verdict == Verdict::Rejected) {
        hold_for_approval(repo, store, state, Version::Committed)?;
    }
    // Commit only the task folder: code the user changed themselves is theirs to commit.
    repo.commit_paths(&[store.dir()], &commit_message(&handoff))?;
    saved_runs::save(repo, store.dir());
    Ok(step_dir)
}

/// What stands before a decision the question about CI came after.
const BEFORE_APPROVAL: &str = "The user's decision just before this one, still to follow:";

/// The user's own decision that the question about CI settings held up. The
/// next role's prompt shows only the last handoff, so the answer to that
/// question must carry it on. `None` when a role's step raised the question.
fn held_decision(store: &TaskStore, state: &TaskState) -> Result<Option<Step>, StoreError> {
    if !matches!(
        state.stage,
        Stage::WaitingForHuman(WaitReason::ApproveCiChange(_))
    ) {
        return Ok(None);
    }
    let last = store.steps()?.pop();
    Ok(last.filter(|step| step.handoff.role == Role::Human))
}

/// `summary` with the start of the `held` decision's, within a summary's limit.
fn with_held_summary(summary: String, held: &str) -> String {
    let used = summary.chars().count() + BEFORE_APPROVAL.len() + " ( )".len();
    // `safe_line` may add a `…` to a text it cuts.
    let room = MAX_TEXT_CHARS.saturating_sub(used + 1);
    if room == 0 {
        return summary;
    }
    format!("{summary} ({BEFORE_APPROVAL} {})", safe_line(held, room))
}

/// Which steps a restore to `step_dir` undoes, for the fact board; `None`
/// when the step is not in the task's history.
fn restore_of(store: &TaskStore, step_dir: &Path) -> Result<Option<Restore>, StoreError> {
    let steps = store.steps()?;
    let label = step_label(step_dir);
    let index = steps.iter().position(|step| step_label(&step.dir) == label);
    Ok(index.map(|index| Restore {
        kept_steps: index + 1,
        done_steps: steps.len(),
    }))
}
