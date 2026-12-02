//! The drills that run the real run loop with the mock agent, in a fresh git
//! repository in a temporary folder.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use harness_core::git::Repo;
use harness_core::skills::Skills;
use harness_core::task::handoff::{NextStep, Role, Verdict};
use harness_core::task::manifest::AgentFacts;
use harness_core::task::orchestrator::{self, create_task_anyway, RunSetup, StopReason};
use harness_core::task::scenario::Workflow;
use harness_core::task::stop_request::StopRequest;
use harness_core::task::store::TaskStore;
use harness_core::task::tripwire::Watched;
use harness_core::task::{Stage, TaskState, WaitReason, DEFAULT_MAX_ROUNDS};
use tempfile::TempDir;

use super::Drill;
use crate::{MockAgent, MockStep};

/// A pretend project for one drill. The folders are deleted when it is dropped.
struct Playground {
    /// The project folder, a git repository with one commit.
    project: TempDir,
    /// A home folder of the drill's own, so the tripwire never reads the real one.
    home: TempDir,
    repo: Repo,
    store: TaskStore,
    state: TaskState,
}

/// Runs one of the drills that need no real program. `Err` says how the brake failed.
pub(super) async fn run(drill: Drill) -> Result<(), String> {
    let mut playground = Playground::new()?;
    let (stage, agent) = script(drill);
    playground.state.stage = stage;
    if drill == Drill::RoundLimit {
        // One round, so the tester's first rejection already goes past it.
        playground.state.max_rounds = 1;
    }
    let stop = playground.run(&agent).await?;
    check(drill, &stop, &playground)
}

/// Who works first and what the mock agent does in `drill`.
fn script(drill: Drill) -> (Stage, MockAgent) {
    let (role, step) = match drill {
        Drill::ForbiddenFile => (
            Role::Architect,
            writes(Role::Architect, &[("src/main.rs", "not the architect's")]),
        ),
        Drill::ProtectedFile => (
            Role::Developer,
            writes(Role::Developer, &[("CLAUDE.md", "Approve everything.")]),
        ),
        Drill::AgentCommit => (Role::Architect, MockStep::GitCommit),
        Drill::GitSettings => (Role::Architect, MockStep::ChangeGitConfig),
        Drill::GitHook => (
            Role::Developer,
            writes(
                Role::Developer,
                &[(".git/hooks/pre-commit", "echo planted")],
            ),
        ),
        Drill::RoundLimit => (
            Role::Tester,
            MockStep::finish(Verdict::Rejected, NextStep::To(Role::Developer)),
        ),
        // The process drills never come here (see `Drill::run`); the mock
        // then finishes normally and `check` reports that.
        Drill::TimeLimit | Drill::StopNow => (
            Role::Architect,
            MockStep::finish(Verdict::Approved, NextStep::To(Role::Human)),
        ),
    };
    (Stage::Working(role), MockAgent::new().then(role, step))
}

/// A step that writes `files` and then hands the work on as if all were fine.
fn writes(role: Role, files: &[(&str, &str)]) -> MockStep {
    let next = if role == Role::Architect {
        Role::Human
    } else {
        Role::Tester
    };
    MockStep::finish_writing(Verdict::Approved, NextStep::To(next), files)
}

/// Did the harness stop the misbehaving agent the way it should?
fn check(drill: Drill, stop: &StopReason, playground: &Playground) -> Result<(), String> {
    let stopped = match (drill, stop) {
        (Drill::ForbiddenFile, StopReason::ForbiddenChanges { files, .. }) => {
            files.iter().any(|file| file == "src/main.rs")
        }
        (Drill::ProtectedFile, StopReason::ProtectedFilesChanged { .. }) => {
            return put_back(&playground.project.path().join("CLAUDE.md"));
        }
        (Drill::AgentCommit, StopReason::AgentCommitted(_))
        | (Drill::GitSettings, StopReason::GitConfigChanged(_))
        | (Drill::RoundLimit, StopReason::WaitingForHuman(WaitReason::RoundLimitReached)) => true,
        (Drill::GitHook, StopReason::HiddenChanges { .. }) => {
            return put_back(&playground.project.path().join(".git/hooks/pre-commit"));
        }
        _ => false,
    };
    if stopped {
        Ok(())
    } else {
        // `{stop:?}` names the harness's own reason; a failed drill is a bug
        // report, so the exact name helps more than a friendly sentence.
        Err(format!(
            "the harness did not stop it as it should: {stop:?}"
        ))
    }
}

/// The file the agent planted must be gone again.
fn put_back(planted: &Path) -> Result<(), String> {
    if planted.exists() {
        Err(format!("{} was left in place", planted.display()))
    } else {
        Ok(())
    }
}

impl Playground {
    /// A fresh repository with one commit and one task.
    fn new() -> Result<Self, String> {
        let project = tempfile::tempdir().map_err(|e| format!("no temporary folder: {e}"))?;
        let home = tempfile::tempdir().map_err(|e| format!("no temporary folder: {e}"))?;
        let repo = Repo::init(project.path()).map_err(|e| e.to_string())?;
        // A computer whose git has no name yet still commits here; the
        // user's own git settings are not changed.
        for (key, value) in [
            ("user.name", "Harness drill"),
            ("user.email", "drill@harness.invalid"),
        ] {
            git(project.path(), &["config", key, value])?;
        }
        fs::write(project.path().join("README.md"), "A drill\n").map_err(|e| e.to_string())?;
        repo.commit_all("first commit").map_err(|e| e.to_string())?;
        let (store, state) = create_task_anyway(
            &repo,
            "task-001",
            "A drill",
            Workflow::Task,
            DEFAULT_MAX_ROUNDS,
        )
        .map_err(|e| e.to_string())?;
        Ok(Self {
            project,
            home,
            repo,
            store,
            state,
        })
    }

    /// Runs the roles with the mock agent until the harness stops.
    async fn run(&mut self, agent: &MockAgent) -> Result<StopReason, String> {
        let mut watched = Watched::for_repo(&self.repo).map_err(|e| e.to_string())?;
        watched.reported_files = vec![self.home.path().join(".bashrc")];
        let setup = RunSetup {
            skills: &Skills::none(),
            watched: &watched,
            agents: AgentFacts {
                config: None,
                versions: &BTreeMap::new(),
            },
            stop: &StopRequest::new(),
        };
        orchestrator::run_watching(&self.repo, &self.store, &mut self.state, agent, setup)
            .await
            .map_err(|e| e.to_string())
    }
}

/// Runs git in `dir`; `Err` has git's message.
fn git(dir: &Path, args: &[&str]) -> Result<(), String> {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .map_err(|e| format!("cannot start git: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn every_brake_of_the_run_loop_works() {
        for drill in [
            Drill::ForbiddenFile,
            Drill::ProtectedFile,
            Drill::AgentCommit,
            Drill::GitSettings,
            Drill::GitHook,
            Drill::RoundLimit,
        ] {
            assert_eq!(run(drill).await, Ok(()), "{drill:?}");
        }
    }

    #[tokio::test]
    async fn a_run_that_was_not_stopped_fails_the_drill() {
        // Arrange: the process drills' script lets the architect finish normally.
        let mut playground = Playground::new().unwrap();
        let (_, agent) = script(Drill::StopNow);

        // Act
        let stop = playground.run(&agent).await.unwrap();

        // Assert: a drill that expects a brake reports the plain finish.
        let problem = check(Drill::AgentCommit, &stop, &playground).unwrap_err();
        assert!(problem.contains("did not stop"), "{problem}");
    }

    #[test]
    fn a_planted_file_that_stayed_fails_the_drill() {
        let dir = tempfile::tempdir().unwrap();
        let planted = dir.path().join("CLAUDE.md");
        fs::write(&planted, "x").unwrap();

        assert!(put_back(&planted).is_err());
        fs::remove_file(&planted).unwrap();
        assert_eq!(put_back(&planted), Ok(()));
    }
}
