//! One role of a run: its tries, until its step is accepted or the run stops.

use std::path::PathBuf;
use std::time::Duration;

use super::accept::{accept_inbox, Acceptance};
use super::changes::{
    after_disconnect, after_failure, check_changes, stop_at_limit, AfterFailure, Folder, RoleAt,
};
use super::guard::Before;
use super::job::{prepare_job, Earlier};
use super::{
    changes, commit_failure_logs, commit_message, manual, protect, role_note, RunError, RunSetup,
    StopReason, ATTEMPTS_PER_ROLE, MAX_PROBLEM, RECONNECT_PAUSES,
};
use crate::git::Repo;
use crate::task::agent::{AgentRunner, RunEnd};
use crate::task::ci_review::{hold_for_approval, Version};
use crate::task::handoff::Handoff;
use crate::task::saved_runs;
use crate::task::store::TaskStore;
use crate::task::{Stage, TaskState, WaitReason};
use crate::text;

/// Runs the role the task is working on. `None`: its step was accepted and
/// committed, so the next role can start; otherwise why the run stops.
pub(super) async fn run_role<A: AgentRunner>(
    repo: &Repo,
    store: &TaskStore,
    state: &mut TaskState,
    agent: &A,
    setup: RunSetup<'_>,
) -> Result<Option<StopReason>, RunError> {
    // The run loop calls this only while a role works.
    let Stage::Working(role) = state.stage else {
        return Ok(None);
    };
    let mut resumed = match changes::folder_for(RoleAt::new(repo, store, state, role))? {
        Folder::Ready(resumed) => resumed,
        Folder::Dirty(files) => return Ok(Some(StopReason::DirtyWorkingTree(files))),
    };

    let mut problem = String::new();
    // Failure logs the harness itself wrote during this role: they are not
    // the agent's changes.
    let mut failure_logs: Vec<PathBuf> = Vec::new();
    let mut failed = 0;
    // The pauses still left after a lost connection, and the one to make now.
    let mut pauses = RECONNECT_PAUSES.into_iter();
    let mut pause = Duration::ZERO;
    while failed < ATTEMPTS_PER_ROLE {
        let before = Before::take(repo, setup.watched)?;
        // From the second attempt on, the agent is told why the one
        // before was not accepted, so it does not repeat the mistake.
        let earlier = Earlier::new(resumed.as_deref(), &problem, pause);
        let (job, manifest) = prepare_job(repo, store, state, role, setup, earlier)?;
        let outcome = agent.run(&job).await;
        pause = Duration::ZERO;
        if let Some(stop) = before.check(repo, setup.watched, role)? {
            return Ok(Some(stop));
        }
        if let Some(stop) =
            protect::put_back_protected(repo, store, state, role, &mut failure_logs)?
        {
            return Ok(Some(stop));
        }
        match &outcome.end {
            RunEnd::Succeeded => {}
            // Not the agent's mistake: its work stays, and it is not told
            // to fix anything.
            RunEnd::Disconnected(_) if pauses.len() > 0 => {
                pause = pauses.next().unwrap_or_default();
                failure_logs.push(store.save_failure_log(state.round, role, &outcome.log)?);
                let at = RoleAt::new(repo, store, state, role);
                match after_disconnect(at, &mut failure_logs)? {
                    AfterFailure::Stop(stop) => return Ok(Some(stop)),
                    AfterFailure::Retry(kept) => resumed = kept,
                }
                continue;
            }
            RunEnd::UsageLimit
            | RunEnd::TimedOut(_)
            | RunEnd::StoppedByUser
            | RunEnd::Disconnected(_)
            | RunEnd::SignInFailed(_) => {
                failure_logs.push(manual::save_stop_log(store, state, role, &outcome)?);
                let at = RoleAt::new(repo, store, state, role);
                let stop = stop_at_limit(at, &outcome.end, &failure_logs)?;
                // «Stop now»: the kept work is recorded; the task waits for the user.
                if stop == StopReason::WaitingForHuman(WaitReason::StoppedByUser(role)) {
                    return manual::wait_for_user(repo, store, state, role).map(Some);
                }
                return Ok(Some(stop));
            }
            RunEnd::Failed(message) => {
                failed += 1;
                let log = store.save_failure_log(state.round, role, &outcome.log)?;
                problem = format!(
                    "the agent failed: {} (full log: {})",
                    text::safe_line(message, MAX_PROBLEM),
                    log.display()
                );
                failure_logs.push(log);
                let at = RoleAt::new(repo, store, state, role);
                // A crash may have left broken work: it is thrown away,
                // unless it continues unfinished work.
                let keep = resumed.is_some();
                match after_failure(at, keep, &mut failure_logs, &mut problem)? {
                    AfterFailure::Stop(stop) => return Ok(Some(stop)),
                    AfterFailure::Retry(kept) => {
                        resumed = kept;
                        continue;
                    }
                }
            }
        }
        if let Some(stop) = check_changes(repo, role, &failure_logs)? {
            return Ok(Some(stop));
        }
        match accept_inbox(store, state, setup.fact_board())? {
            Acceptance::Accepted { handoff, step_dir } => {
                store.save_log(&step_dir, &outcome.log)?;
                store.save_manifest(&step_dir, &manifest)?;
                // The unfinished work is now part of this step, and the
                // user's note for it is used up.
                changes::remove_record(store)?;
                role_note::remove(store)?;
                commit_step(repo, store, state, &handoff)?;
                return Ok(None);
            }
            Acceptance::Refused(why) => {
                failed += 1;
                let log = store.save_failure_log(state.round, role, &outcome.log)?;
                problem = format!("{why} (full log: {})", log.display());
                failure_logs.push(log);
                let at = RoleAt::new(repo, store, state, role);
                // The agent finished its run; only its handoff was wrong
                // (for example the wrong round). Its work stays in the
                // folder, so the retry only has to fix the handoff.
                match after_failure(at, true, &mut failure_logs, &mut problem)? {
                    AfterFailure::Stop(stop) => return Ok(Some(stop)),
                    AfterFailure::Retry(kept) => resumed = kept,
                }
            }
        }
    }
    commit_failure_logs(repo, &failure_logs, state, role, "failed")?;
    Ok(Some(StopReason::RoleFailed { role, problem }))
}

/// Commits the accepted step with everything the role changed, and saves
/// the task's records outside the working folder too (see [`saved_runs`]).
/// Changed CI settings first make the task wait for the user, in the same commit.
fn commit_step(
    repo: &Repo,
    store: &TaskStore,
    state: &mut TaskState,
    handoff: &Handoff,
) -> Result<(), RunError> {
    repo.stage_all()?;
    hold_for_approval(repo, store, state, Version::Staged)?;
    repo.commit_all(&commit_message(handoff))?;
    saved_runs::save(repo, store.dir());
    Ok(())
}
