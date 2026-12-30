//! `harness eval`: does a piece of text (a skill, the common rules) make a
//! role's work better, worse, or no different? And does the fact board?
//!
//! One finished step of a task is frozen and run again with different sets
//! of text (conditions A, B, C, see [`plan::Condition`]) or without the fact
//! board (A, D); each run is scored by probe tests and a blind judge, and a rule written down beforehand
//! decides. Everything lives in `.harness/evals/eval-NNN/`:
//!
//! - `plan.toml`: what is checked and the rule ([`plan`]);
//! - `eval.json`: the plan's hash, the order of the runs, how they went ([`state`]);
//! - `scores.json`: the scores ([`rule`]);
//! - `report.md`: the table and the result, saved when the runs finish ([`report`]).
//!
//! Design: `docs/design.md`, section «harness eval».

pub mod board;
mod files;
pub mod freeze;
pub mod judge;
pub mod plan;
pub mod report;
pub mod rule;
pub mod session;
pub mod state;

use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{AgentKind, Config};
use crate::git::{GitError, Repo, HARNESS_DIR};
use crate::task::branch::{self, BranchError};
use crate::task::handoff::Role;
use files::{broken, io_error, read, to_json, write};
use plan::{Condition, Plan};
use rule::Scores;
use state::{EvalState, Stage};

/// Folder inside `.harness/` where evals are kept.
pub const EVALS_DIR: &str = "evals";
const PLAN_FILE: &str = "plan.toml";
const STATE_FILE: &str = "eval.json";
const SCORES_FILE: &str = "scores.json";

/// The ways planning or reading an eval can fail.
#[derive(Debug, thiserror::Error)]
pub enum EvalError {
    /// The task is not in this project.
    #[error("there is no task {0} in this project")]
    NoTask(String),
    /// The step is not a finished AI step of the task.
    #[error("{task} has no finished step {step} (write it like round-02/03-tester)")]
    NoStep {
        /// The task.
        task: String,
        /// The step as given.
        step: String,
    },
    /// There is no eval with this id.
    #[error("there is no eval {0} (they are named like eval-001)")]
    NoEval(String),
    /// `plan.toml` (or a value for it) is wrong.
    #[error("the plan is not right: {0}")]
    BadPlan(String),
    /// A file of the eval is broken.
    #[error("{path} cannot be read: {why}")]
    Broken {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        why: String,
    },
    /// A file or folder could not be read or written.
    #[error("cannot use {path}: {source}")]
    Io {
        /// The file or folder.
        path: PathBuf,
        /// What the system said.
        source: std::io::Error,
    },
    /// `harness.toml` could not be read.
    #[error(transparent)]
    Config(#[from] crate::config::ConfigError),
    /// The task folders could not be listed.
    #[error(transparent)]
    Branch(#[from] BranchError),
    /// Git could not commit the eval or copy the project.
    #[error(transparent)]
    Git(#[from] GitError),
    /// `plan.toml` was changed after the first run.
    #[error(
        "plan.toml of {0} changed after its first run, so the runs would not match \
         the plan; put it back or plan a new eval"
    )]
    PlanChanged(String),
    /// Every run of the eval is done.
    #[error("{0} is done; plan a new eval to run it again")]
    AlreadyDone(String),
}

/// What the user asks for when planning an eval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRequest {
    /// The task the step comes from.
    pub task: String,
    /// The step, for example `round-02/03-tester`.
    pub step: String,
    /// The conditions; A, B and C when `None`.
    pub conditions: Option<Vec<Condition>>,
    /// Runs per condition; 3 when `None`.
    pub replicates: Option<u32>,
}

/// One eval in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalInfo {
    /// `eval-001`.
    pub id: String,
    /// The task and step it checks, `task-012 round-02/03-tester`.
    pub what: String,
    /// Where it is.
    pub stage: Stage,
}

/// Writes the plan and the state of a new eval and commits them. The agent
/// is the one `harness.toml` gives the step's role; the judge is another.
///
/// # Errors
///
/// The task or step is not there, a value is out of range, or the files
/// cannot be written or committed.
pub fn create(repo: &Repo, request: &PlanRequest) -> Result<String, EvalError> {
    let (role, source) = finished_step(repo, &request.task, &request.step)?;
    let config = Config::load(&repo.root().join(HARNESS_DIR))?;
    let agent = config.role(role)?.agent;
    let mut plan = Plan::new(&request.task, &request.step, agent, judge_for(agent));
    if let Some(conditions) = &request.conditions {
        plan.conditions.clone_from(conditions);
    }
    if let Some(replicates) = request.replicates {
        plan.replicates = replicates;
    }
    plan.check().map_err(EvalError::BadPlan)?;
    board::check(&plan, &source)?;
    let evals = repo.root().join(HARNESS_DIR).join(EVALS_DIR);
    let id = format!("eval-{:03}", next_number(&evals));
    let dir = evals.join(&id);
    fs::create_dir_all(&dir).map_err(|source| io_error(&dir, source))?;
    let text = plan.render().map_err(EvalError::BadPlan)?;
    write(&dir.join(PLAN_FILE), &text)?;
    let state = EvalState::new(&plan, &text, &id);
    write(&dir.join(STATE_FILE), &to_json(&state)?)?;
    let message = format!("harness: eval {id} planned ({} {})", plan.task, plan.step);
    repo.commit_paths(&[&dir], &message)?;
    Ok(id)
}

/// Every eval of the project, oldest first. Broken ones are left out.
pub fn list(repo: &Repo) -> Vec<EvalInfo> {
    let evals = repo.root().join(HARNESS_DIR).join(EVALS_DIR);
    let Ok(entries) = fs::read_dir(&evals) else {
        return Vec::new();
    };
    let mut found: Vec<EvalInfo> = entries
        .flatten()
        .filter_map(|entry| {
            let id = entry.file_name().to_string_lossy().into_owned();
            let (plan, _, state) = load(&entry.path()).ok()?;
            Some(EvalInfo {
                what: format!("{} {}", plan.task, plan.step),
                stage: state.state,
                id,
            })
        })
        .collect();
    found.sort_by(|a, b| a.id.cmp(&b.id));
    found
}

/// The report of the eval `id` (Markdown). It only reads: an agent may ask
/// for it while a run works in the project. The runs save it as
/// `report.md` when they finish.
///
/// # Errors
///
/// No such eval, or one of its files is broken.
pub fn report(repo: &Repo, id: &str) -> Result<String, EvalError> {
    let dir = eval_dir(repo, id)?;
    let (plan, plan_text, state) = load(&dir)?;
    let scores = read_scores(&dir.join(SCORES_FILE))?;
    let unchanged = state.plan_unchanged(&plan_text);
    Ok(report::markdown(
        id,
        &plan,
        &state,
        scores.as_ref(),
        unchanged,
    ))
}

/// The folder of the eval `id`, which must look like `eval-001` and exist.
fn eval_dir(repo: &Repo, id: &str) -> Result<PathBuf, EvalError> {
    let well_formed = id
        .strip_prefix("eval-")
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    let dir = repo.root().join(HARNESS_DIR).join(EVALS_DIR).join(id);
    if !well_formed || !dir.is_dir() {
        return Err(EvalError::NoEval(id.to_string()));
    }
    Ok(dir)
}

/// The role of `step` in `task` and the working folder that holds the task,
/// when that step finished (has `handoff.json`).
fn finished_step(repo: &Repo, task: &str, step: &str) -> Result<(Role, PathBuf), EvalError> {
    let place = branch::task_places(repo)?
        .into_iter()
        // A saved copy has no working folder to run the step again in.
        .find(|place| place.id == task && !place.is_saved_copy())
        .ok_or_else(|| EvalError::NoTask(task.to_string()))?;
    let no_step = || EvalError::NoStep {
        task: task.to_string(),
        step: step.to_string(),
    };
    let role = step_role(step).ok_or_else(no_step)?;
    let handoff = place.runs_dir().join(task).join(step).join("handoff.json");
    if !handoff.is_file() {
        return Err(no_step());
    }
    Ok((role, place.root))
}

/// The AI role of a step named like `round-02/03-tester`; `None` for any
/// other shape (so no `..` or other folder can be named).
fn step_role(step: &str) -> Option<Role> {
    let (round, step) = step.split_once('/')?;
    let digits = |text: &str| text.len() == 2 && text.chars().all(|c| c.is_ascii_digit());
    if !round.strip_prefix("round-").is_some_and(digits) {
        return None;
    }
    let (number, role) = step.split_once('-')?;
    let role: Role = role.parse().ok()?;
    (digits(number) && role != Role::Human).then_some(role)
}

/// The judge for a role's agent: another company's model, so it is not
/// kind to its own kind of work.
fn judge_for(agent: AgentKind) -> AgentKind {
    if agent == AgentKind::Claude {
        AgentKind::Codex
    } else {
        AgentKind::Claude
    }
}

/// The plan, its text and the state of the eval in `dir`.
fn load(dir: &Path) -> Result<(Plan, String, EvalState), EvalError> {
    let plan_path = dir.join(PLAN_FILE);
    let plan_text = read(&plan_path)?;
    let plan = Plan::parse(&plan_text).map_err(|why| broken(&plan_path, why))?;
    let state_path = dir.join(STATE_FILE);
    let state = serde_json::from_str(&read(&state_path)?)
        .map_err(|e| broken(&state_path, e.to_string()))?;
    Ok((plan, plan_text, state))
}

/// `scores.json`, or `None` while there is none.
fn read_scores(path: &Path) -> Result<Option<Scores>, EvalError> {
    if !path.exists() {
        return Ok(None);
    }
    let scores = serde_json::from_str(&read(path)?).map_err(|e| broken(path, e.to_string()))?;
    Ok(Some(scores))
}

/// One more than the highest `eval-NNN` in `evals` (1 when there is none).
fn next_number(evals: &Path) -> u32 {
    let Ok(entries) = fs::read_dir(evals) else {
        return 1;
    };
    let highest = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.strip_prefix("eval-")?.parse::<u32>().ok()
        })
        .max()
        .unwrap_or(0);
    highest + 1
}

#[cfg(test)]
mod tests;
