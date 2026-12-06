//! `harness eval run`: runs the runs of an eval that `harness eval plan`
//! wrote, each in a fresh copy of the project at the start of the frozen
//! step (see `harness_core::eval`).
//!
//! For now only check runs exist (`--mock`): a pretend agent repeats the
//! step's verdict, the probes run for real, and no judge runs. They cost
//! nothing and show that the whole path works before agents are paid for.

mod probes;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use harness_core::config::Config;
use harness_core::eval::freeze;
use harness_core::eval::rule::Score;
use harness_core::eval::session::{self, NextRun, RunFiles, Session, NO_JUDGE};
use harness_core::eval::state::RunRecord;
use harness_core::git::{Repo, HARNESS_DIR};
use harness_core::skills::Skills;
use harness_core::task::agent::AgentRunner;
use harness_core::task::manifest::AgentFacts;
use harness_core::task::orchestrator::{self, RunSetup};
use harness_core::task::run_lock::RunLock;
use harness_core::task::stop_request::StopRequest;
use harness_core::task::store::TaskStore;
use harness_core::task::tripwire::Watched;
use harness_core::task::Stage;

use crate::{MockAgent, MockStep};

/// Runs every run of the eval `id` that is not done yet with the pretend
/// agent, then saves the scores and the report and commits the eval's
/// folder. `say` gets one line per run. Returns the report.
///
/// # Errors
///
/// Another harness works in the project, the eval cannot run (done, plan
/// changed, step not found), or a copy cannot be made. Runs done before the
/// error stay saved, and the next call goes on from there.
pub async fn run_mock(repo: &Repo, id: &str, mut say: impl FnMut(&str)) -> Result<String, String> {
    // The eval commits in the project, like a task's run.
    let _lock = RunLock::hold(repo).map_err(|e| e.to_string())?;
    let mut session = session::begin(repo, id).map_err(|e| e.to_string())?;
    let mut problem = None;
    while let Some(next) = session.next_run() {
        let handoff = &session.frozen.handoff;
        let step = MockStep::finish(handoff.verdict, handoff.next_role);
        let agent = MockAgent::new().then(session.frozen.role, step);
        match one_run(&session, repo.root(), &next, &agent).await {
            Ok((record, score, files)) => {
                say(&format!(
                    "{} of {}: {}",
                    record.label,
                    session.total_runs(),
                    record.status
                ));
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

/// One run: a fresh copy, the role with the condition's skills, the probes.
async fn one_run<A: AgentRunner>(
    session: &Session,
    project: &Path,
    next: &NextRun,
    agent: &A,
) -> Result<(RunRecord, Score, RunFiles), String> {
    let folder = tempfile::tempdir().map_err(|e| format!("no temporary folder: {e}"))?;
    let copy = freeze::copy(&session.frozen, project, folder.path()).map_err(|e| e.to_string())?;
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
    let config = Config::load(&harness).map_err(|e| e.to_string())?;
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
            versions: &BTreeMap::new(),
        },
        stop: &one_step,
    };
    let before = store.steps().map_err(|e| e.to_string())?.len();
    let end = orchestrator::run_watching(&copy, &store, &mut state, agent, setup)
        .await
        .map_err(|e| e.to_string())?;
    let steps = store.steps().map_err(|e| e.to_string())?;
    let finished = steps.get(before).filter(|step| step.handoff.role == role);
    let mut files = RunFiles {
        diff: copy.diff_since(&base).map_err(|e| e.to_string())?,
        ..RunFiles::default()
    };
    if let Some(step) = finished {
        files.handoff = fs::read_to_string(step.dir.join("handoff.json")).unwrap_or_default();
        files.agent_log = probes::hide_secrets(&step.agent_log().unwrap_or_default());
    }
    let (passed, output) = probes::run(&session.plan, &session.dir, folder.path());
    files.probes = output;
    let (points, hard_failed) = session::probe_points(&session.plan, passed, &files.probes);
    let record = RunRecord {
        label: next.label.clone(),
        condition: next.condition,
        status: if finished.is_some() { "done" } else { "failed" }.to_string(),
        valid: true,
        // `{end:?}` names the harness's own reason the step did not finish.
        why: finished
            .is_none()
            .then(|| format!("the role did not finish: {end:?}")),
        hard_failed,
    };
    let scored = Score {
        label: next.label.clone(),
        probes: points,
        judge: 0.0,
        total: points,
        judge_reason: NO_JUDGE.to_string(),
    };
    Ok((record, scored, files))
}

#[cfg(test)]
mod tests;
