//! `harness eval run`: runs the runs of an eval that `harness eval plan`
//! wrote, each in a fresh copy of the project at the start of the frozen
//! step (see `harness_core::eval`).
//!
//! Check runs (`--mock`) use a pretend agent that repeats the step's
//! verdict and no judge: free, they show that the whole path works. Real
//! runs start the role's agent from `harness.toml` and, after the probes,
//! the blind judge ([`judge`]).

mod judge;
mod probes;

use std::fs;
use std::path::Path;

use harness_core::config::Config;
use harness_core::eval::plan::{Condition, Plan};
use harness_core::eval::rule::Score;
use harness_core::eval::session::{self, NextRun, RunFiles, Session};
use harness_core::eval::state::RunRecord;
use harness_core::eval::{board, freeze, EvalError};
use harness_core::git::{Repo, HARNESS_DIR};
use harness_core::retro::usage;
use harness_core::skills::Skills;
use harness_core::task::handoff::Handoff;
use harness_core::task::manifest::{AgentFacts, MANIFEST_FILE};
use harness_core::task::orchestrator::{self, RunSetup};
use harness_core::task::run_lock::RunLock;
use harness_core::task::stop_request::StopRequest;
use harness_core::task::store::TaskStore;
use harness_core::task::tripwire::Watched;
use harness_core::task::Stage;

use crate::build::build_team;
use crate::{AnyAgent, MockAgent, MockStep, Team};

/// Which agents the runs use.
#[derive(Debug, Clone)]
pub enum Agents {
    /// A pretend agent that repeats the step's verdict. `judge` is what a
    /// pretend judge does; `None`: no judge runs (the free check runs).
    Mock {
        /// The pretend judge's step, for tests of the judge's path.
        judge: Option<MockStep>,
    },
    /// The role's agent and the judge from `harness.toml` and `plan.toml`.
    Live,
}

/// Runs every run of the eval `id` that is not done yet, then saves the
/// scores and the report and commits the eval's folder. `say` gets one line
/// per run. Returns the report.
///
/// # Errors
///
/// Another harness works in the project, the eval cannot run (done, plan
/// changed, step not found, no probe command for real runs), or a copy or
/// an agent cannot be made. Runs done before the error stay saved, and the
/// next call goes on from there.
pub async fn run(
    repo: &Repo,
    id: &str,
    agents: &Agents,
    mut say: impl FnMut(&str),
) -> Result<String, String> {
    // The eval commits in the project, like a task's run.
    let _lock = RunLock::hold(repo).map_err(|e| e.to_string())?;
    let mut session = session::begin(repo, id).map_err(|e| e.to_string())?;
    if matches!(agents, Agents::Live) && session.plan.probe_command.trim().is_empty() {
        return Err(format!(
            "fill in probe_command in .harness/evals/{id}/plan.toml first: without probes \
             the paid runs would be scored by the judge alone"
        ));
    }
    let mut problem = None;
    while let Some(next) = session.next_run() {
        match one_run(&session, repo.root(), &next, agents).await {
            Ok((record, score, files)) => {
                say(&run_line(&session, &record, &score));
                if let Err(e) = session.save_run(record, Some(score), &files) {
                    problem = Some(e.to_string());
                    break;
                }
            }
            Err(e) => {
                problem = Some(e);
                break;
            }
        }
    }
    // What was saved is committed either way, so the project stays clean.
    let report = session.finish(repo).map_err(|e| e.to_string())?;
    problem.map_or(Ok(report), Err)
}

/// The check runs of `id` (see [`Agents::Mock`]); as [`run`].
///
/// # Errors
///
/// As [`run`].
pub async fn run_mock(repo: &Repo, id: &str, say: impl FnMut(&str)) -> Result<String, String> {
    run(repo, id, &Agents::Mock { judge: None }, say).await
}

/// `R2 of 9: done, 7.0 points` (and why it does not count).
fn run_line(session: &Session, record: &RunRecord, score: &Score) -> String {
    let line = format!(
        "{} of {}: {}, {:.1} points",
        record.label,
        session.total_runs(),
        record.status,
        score.total
    );
    match &record.why {
        Some(why) => format!("{line} (not counted: {why})"),
        None => line,
    }
}

/// The role's agent for the copy whose settings are `config`.
fn role_team(
    agents: &Agents,
    handoff: &Handoff,
    config: &Config,
    dir: &Path,
) -> Result<Team, String> {
    match agents {
        Agents::Mock { .. } => {
            let step = MockStep::finish(handoff.verdict, handoff.next_role);
            let mock = MockAgent::new().then(handoff.role, step);
            Ok(Team::new().with(handoff.role, AnyAgent::Mock(mock)))
        }
        Agents::Live => build_team(config, dir).map_err(|e| e.to_string()),
    }
}

/// Does a run under `condition` have the fact board? In an eval of the board
/// the condition decides; in any other, `harness.toml` (`setting`).
fn board_for(plan: &Plan, condition: Condition, setting: bool) -> bool {
    if plan.compares_board() {
        condition != Condition::D
    } else {
        setting
    }
}

/// The tokens in an agent's `log`; `None` when it does not say.
fn tokens_in(log: &str) -> Option<u64> {
    usage::from_log(log).map(|used| used.input_tokens + used.output_tokens)
}

/// The tokens of each failed attempt of the task, `None` where a log does not say.
fn failed_tokens(store: &TaskStore) -> Result<Vec<Option<u64>>, String> {
    let logs = store.failure_logs().map_err(|e| e.to_string())?;
    Ok(logs.iter().map(|(_, log)| tokens_in(log)).collect())
}

/// The tokens of one run: its step (`log`) and the attempts refused before
/// it, those in `after` but not yet in `before`. The lists are sorted by file
/// name, so only their sums are compared. `None` when one of them is unknown.
fn run_tokens(log: &str, before: &[Option<u64>], after: &[Option<u64>]) -> Option<u64> {
    let unknown = |all: &[Option<u64>]| all.iter().filter(|tokens| tokens.is_none()).count();
    let sum = |all: &[Option<u64>]| all.iter().flatten().sum::<u64>();
    if unknown(after) > unknown(before) {
        return None;
    }
    Some(tokens_in(log)? + sum(after).saturating_sub(sum(before)))
}

/// The project at the start of the step, for one run, in the empty folder `into`.
fn fresh_copy(
    session: &Session,
    project: &Path,
    next: &NextRun,
    into: &Path,
) -> Result<Repo, EvalError> {
    let copy = freeze::copy(&session.frozen, project, into)?;
    if session.plan.compares_board() {
        board::prepare(&copy, &session.plan.task, next.condition != Condition::D)?;
    }
    Ok(copy)
}

/// One run: a fresh copy, the role with the condition's skills, the
/// probes, the leak audit and (for real runs) the judge.
async fn one_run(
    session: &Session,
    project: &Path,
    next: &NextRun,
    agents: &Agents,
) -> Result<(RunRecord, Score, RunFiles), String> {
    let folder = tempfile::tempdir().map_err(|e| format!("no temporary folder: {e}"))?;
    let copy = fresh_copy(session, project, next, folder.path()).map_err(|e| e.to_string())?;
    let base = copy
        .head()
        .map_err(|e| e.to_string())?
        .ok_or("the copy has no commit")?;
    let task = &session.plan.task;
    let (store, mut state) = TaskStore::open(&copy.runs_dir(), task).map_err(|e| e.to_string())?;
    let role = session.frozen.role;
    if state.stage != Stage::Working(role) {
        return Err(format!(
            "{task} does not start with the {role} before {}; this step cannot be run again",
            session.plan.step
        ));
    }
    let harness = folder.path().join(HARNESS_DIR);
    let mut config = Config::load(&harness).map_err(|e| e.to_string())?;
    config.fact_board = board_for(&session.plan, next.condition, config.fact_board);
    let agent = config.role(role).map_err(|e| e.to_string())?.agent;
    if matches!(agents, Agents::Live) && agent != session.plan.agent {
        return Err(format!(
            "harness.toml now gives the {role} {}, but the plan was made for {}; plan a new eval",
            agent.as_str(),
            session.plan.agent.as_str()
        ));
    }
    let team = role_team(agents, &session.frozen.handoff, &config, folder.path())?;
    let all = Skills::load(&harness, &config).map_err(|e| e.to_string())?;
    let skills = session::condition_skills(&all, role, next.condition);
    let watched = Watched::for_repo(&copy).map_err(|e| e.to_string())?;
    // Exactly one step: the run stops before the next role.
    let one_step = StopRequest::new();
    one_step.toggle_after_step();
    let setup = RunSetup {
        skills: &skills,
        watched: &watched,
        agents: AgentFacts {
            config: Some(&config),
            versions: team.versions(),
        },
        stop: &one_step,
    };
    let before = store.steps().map_err(|e| e.to_string())?.len();
    let failed_before = failed_tokens(&store)?;
    let end = orchestrator::run_watching(&copy, &store, &mut state, &team, setup)
        .await
        .map_err(|e| e.to_string())?;
    let steps = store.steps().map_err(|e| e.to_string())?;
    let finished = steps.get(before).filter(|step| step.handoff.role == role);
    // The judge and the report must not see where the copy was.
    let place = folder.path().display().to_string();
    let mut files = RunFiles {
        diff: copy.diff_since(&base).map_err(|e| e.to_string())?,
        ..RunFiles::default()
    };
    if let Some(step) = finished {
        files.handoff = fs::read_to_string(step.dir.join("handoff.json")).unwrap_or_default();
        files.manifest = fs::read_to_string(step.dir.join(MANIFEST_FILE)).unwrap_or_default();
        files.agent_log = probes::hide_secrets(&step.agent_log().unwrap_or_default());
    }
    let (passed, output) = probes::run(&session.plan, &session.dir, folder.path());
    files.probes = output.replace(&place, "<project>");
    let (points, hard_failed) = session::probe_points(&session.plan, passed, &files.probes);
    let (opened, mut why) = session::skill_reads(&files.agent_log, role, next.condition);
    files.opened = opened.join("\n");
    if finished.is_none() {
        // `{end:?}` names the harness's own reason the step did not finish.
        why = Some(format!("the role did not finish: {end:?}"));
    }
    let description = store.description().unwrap_or_default();
    let materials = harness_core::eval::judge::Materials {
        task: &description,
        diff: &files.diff,
        probes: &files.probes,
        handoff: finished.map(|step| &step.handoff),
    };
    let (judge_points, judge_reason) =
        match judge::score(agents, session, &config, &materials, &next.label).await {
            Ok(scored) => scored,
            Err(e) => {
                why.get_or_insert_with(|| e.clone());
                (0.0, e)
            }
        };
    let record = RunRecord {
        label: next.label.clone(),
        condition: next.condition,
        status: if finished.is_some() { "done" } else { "failed" }.to_string(),
        valid: why.is_none(),
        why,
        hard_failed,
        tokens: run_tokens(&files.agent_log, &failed_before, &failed_tokens(&store)?),
    };
    let scored = Score {
        label: next.label.clone(),
        probes: points,
        judge: judge_points,
        total: points + judge_points,
        judge_reason,
    };
    Ok((record, scored, files))
}

#[cfg(test)]
mod tests;
