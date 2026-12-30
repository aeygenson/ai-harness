//! Running an eval's runs, one after another: what the next run is, which
//! skills its role gets, and saving each run's files and score.
//!
//! The agent itself is started by `harness_agents::eval`; this module only
//! keeps the eval's files. A run that stopped halfway is simply run again:
//! `eval.json` says which runs are done.

use std::fs;
use std::path::PathBuf;

use super::files::{io_error, to_json, write};
use super::plan::{Condition, Plan};
use super::rule::{Score, Scores, SCORES_VERSION};
use super::state::{EvalState, RunRecord, Stage};
use super::{board, eval_dir, freeze, load, read_scores, EvalError, SCORES_FILE, STATE_FILE};
use crate::git::Repo;
use crate::skills::{RoleSkills, Skills};
use crate::task::handoff::Role;

/// The folder inside the eval's folder with one folder per run (`runs/R1`).
const RUNS_DIR: &str = "runs";
const REPORT_FILE: &str = "report.md";

/// The longest log line kept in `opened.txt`; a JSON event line can be long.
const MAX_LOG_LINE: usize = 300;

/// What the judge's part of a score says when no judge ran.
pub const NO_JUDGE: &str = "judge not run (mock)";

/// An eval whose runs are going on.
#[derive(Debug)]
pub struct Session {
    /// `eval-001`.
    pub id: String,
    /// The eval's folder.
    pub dir: PathBuf,
    /// Its plan.
    pub plan: Plan,
    /// Where the step starts.
    pub frozen: freeze::Frozen,
    state: EvalState,
    scores: Scores,
}

/// The next run: its blind label and its condition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextRun {
    /// `R1`, `R2` ...
    pub label: String,
    /// The condition it runs under.
    pub condition: Condition,
}

/// The files one run leaves in `runs/R<n>/`.
#[derive(Debug, Clone, Default)]
pub struct RunFiles {
    /// The role's `handoff.json`; empty when it wrote none.
    pub handoff: String,
    /// What the agent printed (secrets already hidden).
    pub agent_log: String,
    /// The role's changes to the project.
    pub diff: String,
    /// What the probe tests printed.
    pub probes: String,
    /// The lines of the agent's log that name a skill file (see [`skill_reads`]).
    pub opened: String,
    /// The step's `manifest.json`: agent, model, versions and the skills the
    /// role had; empty when the role did not finish.
    pub manifest: String,
}

/// Starts or continues the eval `id`.
///
/// Before the first run the plan may still change (the user fills in the
/// probe command): its hash and the order of the runs are taken afresh.
/// After it, a changed plan is refused.
///
/// # Errors
///
/// No such eval, a broken or changed plan, the eval is done, or the step's
/// start cannot be found.
pub fn begin(repo: &Repo, id: &str) -> Result<Session, EvalError> {
    let dir = eval_dir(repo, id)?;
    let (plan, plan_text, mut state) = load(&dir)?;
    if state.state == Stage::Done {
        return Err(EvalError::AlreadyDone(id.to_string()));
    }
    if state.runs.is_empty() {
        state = EvalState::new(&plan, &plan_text, id);
    } else if !state.plan_unchanged(&plan_text) {
        return Err(EvalError::PlanChanged(id.to_string()));
    }
    let frozen = freeze::find(repo, &plan)?;
    if state.runs.is_empty() {
        // The user may have edited the conditions since the plan was made.
        board::check(&plan, &frozen.source)?;
    }
    let scores = read_scores(&dir.join(SCORES_FILE))?.unwrap_or(Scores {
        schema_version: SCORES_VERSION,
        scores: Vec::new(),
    });
    Ok(Session {
        id: id.to_string(),
        dir,
        plan,
        frozen,
        state,
        scores,
    })
}

impl Session {
    /// The run to do next; `None` when every run is done.
    pub fn next_run(&self) -> Option<NextRun> {
        let done = self.state.runs.len();
        let condition = *self.state.order.get(done)?;
        Some(NextRun {
            label: format!("R{}", done + 1),
            condition,
        })
    }

    /// How many runs are not done yet.
    pub fn runs_left(&self) -> usize {
        self.state.order.len().saturating_sub(self.state.runs.len())
    }

    /// How many runs the eval has in all.
    pub fn total_runs(&self) -> usize {
        self.state.order.len()
    }

    /// Saves one run's files, its record and its score, so a stopped eval
    /// continues with the next run.
    ///
    /// # Errors
    ///
    /// A file cannot be written.
    pub fn save_run(
        &mut self,
        record: RunRecord,
        score: Option<Score>,
        files: &RunFiles,
    ) -> Result<(), EvalError> {
        let run_dir = self.dir.join(RUNS_DIR).join(&record.label);
        fs::create_dir_all(&run_dir).map_err(|source| io_error(&run_dir, source))?;
        if !files.handoff.is_empty() {
            write(&run_dir.join("handoff.json"), &files.handoff)?;
        }
        write(&run_dir.join("agent.log"), &files.agent_log)?;
        write(&run_dir.join("diff.patch"), &files.diff)?;
        write(&run_dir.join("probes.txt"), &files.probes)?;
        if !files.manifest.is_empty() {
            write(&run_dir.join("manifest.json"), &files.manifest)?;
        }
        if !files.opened.is_empty() {
            write(&run_dir.join("opened.txt"), &files.opened)?;
        }
        self.state.runs.push(record);
        self.state.state = Stage::Running;
        self.scores.scores.extend(score);
        self.save()
    }

    /// Ends the eval when every run is done, writes `report.md` and commits
    /// the eval's folder. Returns the report.
    ///
    /// # Errors
    ///
    /// A file cannot be written or git cannot commit.
    pub fn finish(mut self, repo: &Repo) -> Result<String, EvalError> {
        if self.next_run().is_none() {
            self.state.state = Stage::Done;
        }
        self.save()?;
        let report = super::report(repo, &self.id)?;
        if self.state.state == Stage::Done {
            write(&self.dir.join(REPORT_FILE), &report)?;
        }
        let message = format!(
            "harness: eval {} {} ({} of {} runs)",
            self.id,
            self.state.state.as_str(),
            self.state.runs.len(),
            self.total_runs()
        );
        repo.commit_paths(&[&self.dir], &message)?;
        Ok(report)
    }

    fn save(&self) -> Result<(), EvalError> {
        write(&self.dir.join(STATE_FILE), &to_json(&self.state)?)?;
        write(&self.dir.join(SCORES_FILE), &to_json(&self.scores)?)
    }
}

/// The skills `role` gets under `condition`: A and D everything `harness.toml`
/// gives it (D only lacks the fact board), B only its own base skill (no common rules, no agent note, no
/// chosen skills), C none. The prompt's frame (the task, what the role may
/// change, the handoff format) is the same in A, B and C.
pub fn condition_skills(all: &Skills, role: Role, condition: Condition) -> Skills {
    let full = all.for_role(role);
    let chosen = match condition {
        Condition::A | Condition::D => full,
        Condition::B => RoleSkills {
            base: full
                .base
                .into_iter()
                .filter(|skill| skill.name == role.as_str())
                .collect(),
            ..RoleSkills::default()
        },
        Condition::C => RoleSkills::default(),
    };
    Skills::none().with_role(role, chosen)
}

/// The lines of an agent's `log` that name a skill file under
/// `.harness/skills/`, and why the run does not count when the condition
/// did not give the role that file (an agent can read skill files from the
/// disk itself). A heuristic: logs differ between agents, and a line that
/// names a file may only mention it.
pub fn skill_reads(log: &str, role: Role, condition: Condition) -> (Vec<String>, Option<String>) {
    let marker = format!("{}/{}/", crate::git::HARNESS_DIR, crate::skills::SKILLS_DIR);
    let own = format!("{marker}{}.md", role.as_str());
    let lines: Vec<String> = log
        .lines()
        .filter(|line| line.contains(&marker))
        .map(|line| crate::text::safe_line(line, MAX_LOG_LINE))
        .collect();
    let allowed = |line: &String| match condition {
        Condition::A | Condition::D => true,
        // B has the role's own skill; any other skill file is a leak.
        Condition::B => line.matches(&marker).count() == line.matches(&own).count(),
        Condition::C => false,
    };
    let why = lines.iter().find(|line| !allowed(line)).map(|line| {
        format!("the agent read a skill file condition {condition} does not have: {line}")
    });
    (lines, why)
}

/// The line a probe command may print to say how many probes passed, like
/// `probes passed: 3/4`; the last such line counts.
const PASSED_LINE: &str = "probes passed:";

/// The probes' points of a run and whether a hard probe failed. When the
/// output has a `probes passed: K/N` line, the points are that share of
/// `probe_weight`; otherwise all of them when the command passed, none when
/// it failed. A hard probe counts as failed when the failing output names it.
pub fn probe_points(plan: &Plan, passed: bool, output: &str) -> (f64, bool) {
    let weight = f64::from(plan.rule.probe_weight);
    let hard_failed = !passed
        && plan
            .hard_probes
            .iter()
            .any(|name| !name.is_empty() && output.contains(name.as_str()));
    let points = match passed_share(output) {
        Some(share) => weight * share,
        None if passed => weight,
        None => 0.0,
    };
    (points, hard_failed)
}

/// `K / N` from the last `probes passed: K/N` line, when it makes sense.
fn passed_share(output: &str) -> Option<f64> {
    let line = output
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix(PASSED_LINE))?;
    let (passed, total) = line.trim().split_once('/')?;
    let passed: u32 = passed.trim().parse().ok()?;
    let total: u32 = total.trim().parse().ok()?;
    (total > 0 && passed <= total).then(|| f64::from(passed) / f64::from(total))
}

#[cfg(test)]
mod tests;
