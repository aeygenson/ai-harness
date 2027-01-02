//! The loop that runs roles one after another until the task has to stop.
//!
//! Around every role the harness uses git:
//!
//! 1. Before: the project must have no uncommitted changes, so everything that
//!    changes afterwards was done by this role. Stub lines an unwatched run of
//!    Claude Code left in `.git/info/exclude` are removed first, so they hide
//!    nothing, and so are the empty untracked stub files an earlier role left,
//!    except those of unfinished work a limit left (see
//!    [`crate::task::agent_stubs`]).
//! 2. After: git's hooks and a few files outside the project are compared
//!    with before (see [`crate::task::tripwire`]), and the empty stub files
//!    Claude Code made are removed; files no role may change
//!    (agent instructions and settings, the harness's own files) are put back
//!    at once; then the changed files are
//!    checked against the role's permissions and against [`MAX_CHANGE_BYTES`],
//!    so build output never lands in git.
//! 3. If the role's work is accepted, everything is committed:
//!    `task-001 round 2: tester (rejected) - ...`. If it changed settings of
//!    CI, the task then waits for the user's approval (see
//!    [`crate::task::ci_review`]). An attempt whose agent
//!    failed is thrown away; its changes are kept as a patch next to its log
//!    first. An attempt whose agent finished but whose handoff was refused (or
//!    missing) keeps its changes in the folder as unfinished work. Either way
//!    the next attempt is told why the one before was not accepted.
//!
//! The user can stop a run (see [`manual`]): after the running role's step, or at
//! once, keeping the role's unfinished changes like a time limit does.

mod accept;
mod changes;
mod create;
mod guard;
mod human;
mod job;
mod manual;
mod patch;
mod protect;
mod restore;
mod role_note;
mod size;
mod stop;

pub use changes::unfinished_left;
pub use create::{
    create_project_task, create_task, create_task_anyway, same_task, words, SameText,
};
pub use human::{ask_for_rethink, record_human_decision, HumanDecision};
pub use manual::continue_stopped;
pub use role_note::{note_for_role, MAX_ROLE_NOTE_CHARS};
pub use size::oversized_changes;
pub use stop::{GitAfterRole, RunError, StopReason};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::config::{AgentKind, Config};
use crate::git::{GitError, Repo};
use crate::skills::Skills;
use crate::task::agent::{AgentRunner, RunEnd};
use crate::task::agent_stubs;
use crate::task::ci_review::{hold_for_approval, Version};
use crate::task::handoff::{Handoff, Role, Verdict};
use crate::task::manifest::AgentFacts;
use crate::task::saved_runs;
use crate::task::stop_request::StopRequest;
use crate::task::store::TaskStore;
use crate::task::tripwire::Watched;
use crate::task::{Stage, TaskState, WaitReason};
use crate::text;
use accept::{accept_inbox, Acceptance};
use changes::{after_failure, check_changes, stop_at_limit, AfterFailure, RoleAt};
use guard::Before;
use job::{prepare_job, Earlier};

/// How many times one role may try before the harness gives up and asks the user.
pub const ATTEMPTS_PER_ROLE: u32 = 2;

/// A role's change bigger than this (one file, or the new files of one folder)
/// is not committed. It is almost always build output or downloaded packages
/// (`target/`, `node_modules/`, `bin/`) that belong in `.gitignore`, whatever
/// the project is written in.
pub const MAX_CHANGE_BYTES: u64 = 50 * 1024 * 1024;

/// Safety net: never run more than this many roles in one call to `run`.
pub const MAX_STEPS_PER_RUN: u32 = 50;

/// Runs roles until the task is done or someone has to look at it.
///
/// Returns `Err` only for real problems of the harness itself (for example the
/// disk is full). Mistakes of an agent are a `StopReason`, not an error.
pub async fn run<A: AgentRunner>(
    repo: &Repo,
    store: &TaskStore,
    state: &mut TaskState,
    agent: &A,
) -> Result<StopReason, RunError> {
    let watched = Watched::for_repo(repo)?;
    let setup = RunSetup {
        skills: &Skills::none(),
        watched: &watched,
        agents: AgentFacts {
            config: None,
            versions: &BTreeMap::new(),
        },
        // Nobody can press a stop button here.
        stop: &StopRequest::new(),
    };
    run_watching(repo, store, state, agent, setup).await
}

/// A project's settings for [`run_project`].
#[derive(Debug, Clone, Copy)]
pub struct Project<'a> {
    /// The project's `harness.toml`.
    pub config: &'a Config,
    /// The roles' skills from `harness.toml`.
    pub skills: &'a Skills,
    /// What each agent's `--version` said, for the steps' manifests.
    pub agent_versions: &'a BTreeMap<AgentKind, String>,
    /// The user's stop buttons (see [`manual`]); a new [`StopRequest`] when
    /// nobody can press them.
    pub stop: &'a StopRequest,
}

/// Like [`run`], with the project's skills and settings: every role gets its
/// skills, and every step's manifest names the agent, model and versions.
pub async fn run_project<A: AgentRunner>(
    repo: &Repo,
    store: &TaskStore,
    state: &mut TaskState,
    agent: &A,
    project: Project<'_>,
) -> Result<StopReason, RunError> {
    let watched = Watched::for_repo(repo)?;
    let setup = RunSetup {
        skills: project.skills,
        watched: &watched,
        agents: AgentFacts {
            config: Some(project.config),
            versions: project.agent_versions,
        },
        stop: project.stop,
    };
    run_watching(repo, store, state, agent, setup).await
}

/// What every role of a run gets besides the agent.
#[derive(Debug, Clone, Copy)]
pub struct RunSetup<'a> {
    /// The roles' skills from `harness.toml`.
    pub skills: &'a Skills,
    /// The files the tripwire watches (see [`crate::task::tripwire`]).
    pub watched: &'a Watched,
    /// The settings and versions the steps' manifests record.
    pub agents: AgentFacts<'a>,
    /// The user's stop buttons (see [`manual`]).
    pub stop: &'a StopRequest,
}

impl RunSetup<'_> {
    /// Does `harness.toml` switch the fact board on (see [`crate::task::board`])?
    fn fact_board(&self) -> bool {
        self.agents.config.is_some_and(|config| config.fact_board)
    }
}

/// Like [`run_project`], with the files the tripwire watches given
/// (tests watch a temporary home folder instead of the real one).
pub async fn run_watching<A: AgentRunner>(
    repo: &Repo,
    store: &TaskStore,
    state: &mut TaskState,
    agent: &A,
    setup: RunSetup<'_>,
) -> Result<StopReason, RunError> {
    repo.ensure_harness_ignores()?;
    // Has a step of this run been accepted? Then «Stop after this step» stops.
    let mut step_done = false;
    for _ in 0..MAX_STEPS_PER_RUN {
        let role = match state.stage {
            Stage::Done => return Ok(StopReason::Done),
            Stage::WaitingForHuman(reason) => return Ok(StopReason::WaitingForHuman(reason)),
            Stage::Working(role) => role,
        };
        if let Some(stop) = manual::stop_before(repo, store, state, role, setup.stop, step_done)? {
            return Ok(stop);
        }

        // Before looking at git status: a block an unwatched run of Claude
        // Code left in `info/exclude` would hide files from it.
        agent_stubs::clear_stub_block(repo)?;
        // Claude Code's empty stub files an earlier role left (for example
        // after a stop by the tripwire) are not the user's changes. Files of
        // recorded unfinished work stay: an empty one there is the role's.
        agent_stubs::remove_leftover_stubs(repo, &changes::recorded_files(store))?;
        // A limit stopped this role's last run in this round: its unfinished
        // changes are still in the folder, exactly as recorded, and the agent
        // continues from them. Any other change stops the run.
        let mut resumed = changes::resumable(RoleAt::new(repo, store, state, role))?;
        if resumed.is_none() {
            let dirty = repo.changed_files()?;
            if !dirty.is_empty() {
                return Ok(StopReason::DirtyWorkingTree(dirty));
            }
        }

        let mut problem = String::new();
        let mut accepted = false;
        // Failure logs the harness itself wrote during this role: they are not
        // the agent's changes.
        let mut failure_logs: Vec<PathBuf> = Vec::new();
        for _ in 0..ATTEMPTS_PER_ROLE {
            let before = Before::take(repo, setup.watched)?;
            // From the second attempt on, the agent is told why the one
            // before was not accepted, so it does not repeat the mistake.
            let earlier = Earlier::new(resumed.as_deref(), &problem);
            let (job, manifest) = prepare_job(repo, store, state, role, setup, earlier)?;
            let outcome = agent.run(&job).await;
            if let Some(stop) = before.check(repo, setup.watched, role)? {
                return Ok(stop);
            }
            if let Some(stop) =
                protect::put_back_protected(repo, store, state, role, &mut failure_logs)?
            {
                return Ok(stop);
            }
            match &outcome.end {
                RunEnd::Succeeded => {}
                RunEnd::UsageLimit | RunEnd::TimedOut(_) | RunEnd::StoppedByUser => {
                    failure_logs.push(manual::save_stop_log(store, state, role, &outcome)?);
                    let at = RoleAt::new(repo, store, state, role);
                    let stop = stop_at_limit(at, &outcome.end, &failure_logs)?;
                    // «Stop now»: the kept work is recorded; the task waits for the user.
                    if stop == StopReason::WaitingForHuman(WaitReason::StoppedByUser(role)) {
                        return manual::wait_for_user(repo, store, state, role);
                    }
                    return Ok(stop);
                }
                RunEnd::Failed(message) => {
                    let log = store.save_failure_log(state.round, role, &outcome.log)?;
                    problem = format!(
                        "the agent failed: {} (full log: {})",
                        text::safe_line(message, 500),
                        log.display()
                    );
                    failure_logs.push(log);
                    let at = RoleAt::new(repo, store, state, role);
                    // A crash may have left broken work: it is thrown away,
                    // unless it continues unfinished work.
                    let keep = resumed.is_some();
                    match after_failure(at, keep, &mut failure_logs, &mut problem)? {
                        AfterFailure::Stop(stop) => return Ok(stop),
                        AfterFailure::Retry(kept) => {
                            resumed = kept;
                            continue;
                        }
                    }
                }
            }
            if let Some(stop) = check_changes(repo, role, &failure_logs)? {
                return Ok(stop);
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
                    accepted = true;
                    step_done = true;
                    break;
                }
                Acceptance::Refused(why) => {
                    let log = store.save_failure_log(state.round, role, &outcome.log)?;
                    problem = format!("{why} (full log: {})", log.display());
                    failure_logs.push(log);
                    let at = RoleAt::new(repo, store, state, role);
                    // The agent finished its run; only its handoff was wrong
                    // (for example the wrong round). Its work stays in the
                    // folder, so the retry only has to fix the handoff.
                    match after_failure(at, true, &mut failure_logs, &mut problem)? {
                        AfterFailure::Stop(stop) => return Ok(stop),
                        AfterFailure::Retry(kept) => resumed = kept,
                    }
                }
            }
        }
        if !accepted {
            commit_failure_logs(repo, &failure_logs, state, role, "failed")?;
            return Ok(StopReason::RoleFailed { role, problem });
        }
    }
    Ok(StopReason::StepLimitReached)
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

/// Commits only the failure logs (nothing an agent wrote), so the next run
/// starts with a clean project.
pub(super) fn commit_failure_logs(
    repo: &Repo,
    logs: &[PathBuf],
    state: &TaskState,
    role: Role,
    what: &str,
) -> Result<(), GitError> {
    let message = format!("{} round {}: {} {what}", state.task_id, state.round, role);
    let paths: Vec<&Path> = logs.iter().map(PathBuf::as_path).collect();
    repo.commit_paths(&paths, &message)?;
    // The logs are in the task's folder of `repo`, where the run keeps it.
    saved_runs::save(repo, &repo.runs_dir().join(&state.task_id));
    Ok(())
}

/// `task-001 round 2: tester (rejected) - Parser fails on empty input`
fn commit_message(handoff: &Handoff) -> String {
    const MAX_SUMMARY: usize = 60;
    let verdict = match handoff.verdict {
        Verdict::Approved => "approved",
        Verdict::Rejected => "rejected",
        Verdict::NeedsHuman => "needs human",
    };
    let first_line = handoff.summary.lines().next().unwrap_or("").trim();
    let mut summary: String = first_line.chars().take(MAX_SUMMARY).collect();
    if first_line.chars().count() > MAX_SUMMARY {
        summary.push('…');
    }
    format!(
        "{} round {}: {} ({verdict}) - {summary}",
        handoff.task_id, handoff.round, handoff.role,
    )
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::task::scenario::Workflow;

    #[test]
    fn only_the_most_exact_oversized_path_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let write = |path: &str, bytes: usize| {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, vec![b'x'; bytes]).unwrap();
        };
        write("src/main.rs", 10);
        write("app/node_modules/a/index.js", 60);
        write("app/node_modules/b/index.js", 60);
        write("app/package.json", 10);
        write("data.bin", 200);
        let files: Vec<String> = [
            "src/main.rs",
            "app/node_modules/a/index.js",
            "app/node_modules/b/index.js",
            "app/package.json",
            "data.bin",
            "gone.txt", // deleted: no size
        ]
        .map(String::from)
        .to_vec();

        assert_eq!(
            oversized_changes(dir.path(), &files, 100),
            vec![
                ("app/node_modules".to_string(), 120),
                ("data.bin".to_string(), 200),
            ]
        );
        // A folder git lists as a whole (a nested repository) is counted too.
        assert_eq!(
            oversized_changes(dir.path(), &["app/".to_string()], 100),
            vec![("app".to_string(), 130)]
        );
        // Many small parts: the change as a whole is too big.
        assert_eq!(
            oversized_changes(dir.path(), &files[..4], 150),
            Vec::<(String, u64)>::new()
        );
        assert_eq!(
            oversized_changes(dir.path(), &files[..4], 135),
            vec![(".".to_string(), 140)]
        );
        assert_eq!(
            oversized_changes(dir.path(), &files, 1000),
            Vec::<(String, u64)>::new()
        );
    }

    #[test]
    fn the_same_text_does_not_make_a_second_unfinished_task() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        create_task(
            &repo,
            "task-001",
            "Fix the demo:\n  two defects.",
            Workflow::Task,
            5,
        )
        .unwrap();

        // A copy that differs only in spaces and line breaks is the same task.
        let error = create_task(
            &repo,
            "task-002",
            "Fix the demo: two defects.\n",
            Workflow::Task,
            5,
        )
        .unwrap_err();
        assert!(
            matches!(&error, RunError::SameTask { task, .. } if task == "task-001"),
            "{error:?}"
        );
        assert!(
            error.to_string().contains("task-001 already has this text"),
            "{error}"
        );
        assert!(!repo.runs_dir().join("task-002").exists());

        // Another text is a new task; on purpose, the same text too.
        create_task(
            &repo,
            "task-002",
            "Fix the demo: one defect.",
            Workflow::Task,
            5,
        )
        .unwrap();
        create_task_anyway(
            &repo,
            "task-003",
            "Fix the demo: two defects.",
            Workflow::Task,
            5,
        )
        .unwrap();

        // A finished task may be given again.
        let runs = repo.runs_dir();
        for id in ["task-001", "task-003"] {
            std::fs::write(
                runs.join(id).join("state.json"),
                format!(r#"{{"task_id":"{id}","round":1,"max_rounds":5,"stage":"done"}}"#),
            )
            .unwrap();
        }
        assert_eq!(
            same_task(&repo, "Fix the demo: two defects.").unwrap(),
            None
        );
        create_task(
            &repo,
            "task-004",
            "Fix the demo: two defects.",
            Workflow::Task,
            5,
        )
        .unwrap();
    }
}
