//! The frozen start of the step an eval runs again, and fresh copies of it.
//!
//! The start is the commit before the step's own commit (the one that added
//! its `handoff.json`): the project, the task's `state.json` and the earlier
//! steps exactly as the role found them. Each run gets a copy of its own in
//! a temporary folder, with only the history up to that commit, so the role
//! cannot read how the step really went.

use std::fs;
use std::path::{Component, Path, PathBuf};

use super::files::{broken, io_error, read};
use super::plan::Plan;
use super::{finished_step, EvalError, EVALS_DIR};
use crate::config::{Config, CONFIG_FILE};
use crate::git::{Repo, HARNESS_DIR};
use crate::plugins::{copy_dir, relative_path};
use crate::skills::SKILLS_DIR;
use crate::task::handoff::{Handoff, Role};

/// Where the step an eval runs again starts.
#[derive(Debug, Clone)]
pub struct Frozen {
    /// The working folder that holds the task (the project, or the task's own folder).
    pub source: PathBuf,
    /// The commit before the step: every copy starts here.
    pub commit: String,
    /// The step's role.
    pub role: Role,
    /// The handoff the role really wrote in the step.
    pub handoff: Handoff,
}

/// Finds the start of the plan's step.
///
/// # Errors
///
/// The step is not a finished step of the task, or its commit is not in git.
pub fn find(repo: &Repo, plan: &Plan) -> Result<Frozen, EvalError> {
    let (role, source) = finished_step(repo, &plan.task, &plan.step)?;
    let handoff_file = format!(
        "{HARNESS_DIR}/runs/{}/{}/handoff.json",
        plan.task, plan.step
    );
    let source_repo = Repo::open(&source)?;
    let added = source_repo
        .find_commit_adding(&handoff_file)?
        .ok_or_else(|| EvalError::NoStep {
            task: plan.task.clone(),
            step: plan.step.clone(),
        })?;
    let commit = source_repo.parent_of(&added)?;
    let path = source.join(&handoff_file);
    let handoff = serde_json::from_str(&read(&path)?).map_err(|e| broken(&path, e.to_string()))?;
    Ok(Frozen {
        source,
        commit,
        role,
        handoff,
    })
}

/// A fresh copy of the frozen start in `into` (an empty folder), with the
/// project's current `harness.toml`, skills and plugin folders: those are
/// the text an eval checks, and a plugin added after the step must be there
/// for the settings to load. Other evals are left out. Everything is committed, so the role
/// starts on a clean folder as in a real run.
///
/// # Errors
///
/// Git or the file system failed.
pub fn copy(frozen: &Frozen, project: &Path, into: &Path) -> Result<Repo, EvalError> {
    let copy = Repo::snapshot(&frozen.source, &frozen.commit, into)?;
    let mine = project.join(HARNESS_DIR);
    let theirs = into.join(HARNESS_DIR);
    let config = mine.join(CONFIG_FILE);
    if config.is_file() {
        fs::create_dir_all(&theirs).map_err(|source| io_error(&theirs, source))?;
        let target = theirs.join(CONFIG_FILE);
        fs::copy(&config, &target).map_err(|source| io_error(&target, source))?;
    }
    let skills = theirs.join(SKILLS_DIR);
    remove_dir(&skills)?;
    let my_skills = mine.join(SKILLS_DIR);
    if my_skills.is_dir() {
        copy_dir(&my_skills, &skills).map_err(|source| io_error(&skills, source))?;
    }
    copy_plugins(&mine, project, into)?;
    remove_dir(&theirs.join(EVALS_DIR))?;
    copy.commit_all("harness eval: the project's current settings and skills")?;
    Ok(copy)
}

/// Puts the folder of every plugin in the project's `harness.toml` into the
/// copy as it is in the project now.
fn copy_plugins(harness_dir: &Path, project: &Path, into: &Path) -> Result<(), EvalError> {
    if !harness_dir.join(CONFIG_FILE).is_file() {
        return Ok(());
    }
    let config = Config::load(harness_dir)?;
    for (name, plugin) in &config.plugins {
        let relative = relative_path(name, plugin);
        // Only folders inside the project; loading the settings refuses others.
        let inside = Path::new(&relative)
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
        let from = project.join(&relative);
        if !inside || !from.is_dir() {
            continue;
        }
        let to = into.join(&relative);
        remove_dir(&to)?;
        copy_dir(&from, &to).map_err(|source| io_error(&to, source))?;
    }
    Ok(())
}

/// Removes `dir` with everything in it; nothing to do when it is not there.
fn remove_dir(dir: &Path) -> Result<(), EvalError> {
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(|source| io_error(dir, source))?;
    }
    Ok(())
}
