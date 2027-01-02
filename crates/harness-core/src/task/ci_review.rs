//! Changes to the settings of CI (the service that builds and checks the
//! project on a server) go on only with the user's approval.
//!
//! CI settings are commands that run outside this computer, often with the
//! project's secrets, and they decide which checks a pull request must pass.
//! So a role may change them (a task can really need it), but the work then
//! waits for the user ([`WaitReason::ApproveCiChange`]) before another role
//! takes it over and before the task is done. Nothing is pushed to GitHub
//! before a task is done, so an unapproved change never leaves this computer
//! through the harness.
//!
//! What counts as changed is read from git: the CI files that differ from the
//! last version the user approved, or from the start of the task. So a change
//! that is taken back needs no approval, and a change made after an approval
//! needs a new one.
//!
//! Known limit: only the settings files themselves are recognised, not the
//! scripts they start (`scripts/check.sh`, `package.json`).

use serde::{Deserialize, Serialize};

use crate::git::{GitError, Repo};
use crate::task::handoff::{NextStep, Role};
use crate::task::orchestrator::RunError;
use crate::task::permissions::{name_matches, path_parts};
use crate::task::store::TaskStore;
use crate::task::{Stage, TaskState, WaitReason};
use crate::text;

/// Folders with CI settings, in small letters, as the parts of their path.
/// They count at any depth: the project may be a folder of a larger repository.
const CI_FOLDERS: &[&[&str]] = &[
    &[".github", "workflows"],
    // GitHub's reusable steps, which the workflows run.
    &[".github", "actions"],
    &[".gitea", "workflows"],
    &[".forgejo", "workflows"],
    &[".gitlab", "ci"],
    &[".circleci"],
    &[".buildkite"],
    &[".woodpecker"],
    &[".teamcity"],
    &[".semaphore"],
    &[".azure-pipelines"],
    &[".azuredevops"],
    &[".tekton"],
    &[".builds"],
];

/// Names of files with CI settings, in small letters; `*` means any letters.
const CI_FILES: &[&str] = &[
    ".gitlab-ci*",
    // The usual name of a file the main GitLab settings include.
    "*.gitlab-ci.y*ml",
    // A reusable GitHub step may also live outside `.github`.
    "action.y*ml",
    "jenkinsfile*",
    "*.jenkinsfile",
    "azure-pipelines*.y*ml",
    "bitbucket-pipelines.y*ml",
    ".travis.y*ml",
    "appveyor.y*ml",
    ".appveyor.y*ml",
    ".drone.y*ml",
    ".woodpecker.y*ml",
    ".cirrus.y*ml",
    ".build.y*ml",
    // Google Cloud Build, AWS CodeBuild, Codemagic, Bitrise.
    "cloudbuild.y*ml",
    "cloudbuild.json",
    "buildspec.y*ml",
    "codemagic.y*ml",
    "bitrise.y*ml",
];

/// The longest path shown to the user, in characters.
const MAX_PATH_CHARS: usize = 200;

/// Which version of the project's files is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Version {
    /// What is staged: a role's step just before its commit.
    Staged,
    /// The last commit: at the user's decision, whose commit leaves their own
    /// uncommitted edits alone.
    Committed,
}

/// What the task remembers about changes to CI settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiReview {
    /// The commit whose CI settings the user approved last; `None` until
    /// they approve a change in this task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_commit: Option<String>,
    /// The changed files that wait for the user's approval now, safe to show.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting_files: Vec<String>,
}

impl CiReview {
    /// True while there is nothing to remember: `state.json` leaves it out then.
    pub fn is_empty(&self) -> bool {
        self.approved_commit.is_none() && self.waiting_files.is_empty()
    }
}

/// Is the file at `path` (with `/`) a settings file of a CI service?
///
/// Letter case does not count: macOS and Windows treat `.GitHub` and
/// `.github` as the same folder.
pub fn is_ci_file(path: &str) -> bool {
    let path = path.to_lowercase();
    let parts = path_parts(&path);
    let in_ci_folder = CI_FOLDERS
        .iter()
        .any(|folder| parts.windows(folder.len()).any(|place| place == *folder));
    in_ci_folder
        || parts
            .last()
            .is_some_and(|file| CI_FILES.iter().any(|name| name_matches(name, file)))
}

/// Makes the task wait for the user if its next step would take over CI
/// settings they have not approved. Call it after a step is recorded and before its
/// commit, which then carries it.
///
/// The developer never causes the question: they may still be working on the
/// change, or taking it back. Nor does an architect who designs: the work
/// comes back through the developer. A task that waits for the user for another
/// reason is asked about when their decision sends it on.
pub(super) fn hold_for_approval(
    repo: &Repo,
    store: &TaskStore,
    state: &mut TaskState,
    version: Version,
) -> Result<(), RunError> {
    let next = match state.stage {
        Stage::Done => NextStep::Done,
        Stage::Working(Role::Architect) if !state.architect_job.is_review() => return Ok(()),
        Stage::Working(Role::Developer) | Stage::WaitingForHuman(_) => return Ok(()),
        Stage::Working(role) => NextStep::To(role),
    };
    let files = unapproved_files(repo, store, state, version)?;
    if files.is_empty() {
        return Ok(());
    }
    let mut held = state.clone();
    held.stage = Stage::WaitingForHuman(WaitReason::ApproveCiChange(next));
    held.ci_review.waiting_files = files
        .iter()
        .map(|file| text::safe_line(file, MAX_PATH_CHARS))
        .collect();
    store.save_state(&held)?;
    *state = held;
    Ok(())
}

/// The CI files whose `version` differs from the one the user approved,
/// or from the start of the task while they approved none.
fn unapproved_files(
    repo: &Repo,
    store: &TaskStore,
    state: &TaskState,
    version: Version,
) -> Result<Vec<String>, GitError> {
    let approved = state.ci_review.approved_commit.clone();
    let base = match approved.filter(|commit| repo.has_commit(commit)) {
        Some(commit) => Some(commit),
        None => start_of_task(repo, store)?,
    };
    let files = match base {
        Some(commit) => match version {
            Version::Staged => repo.staged_since(&commit)?,
            Version::Committed => repo.committed_since(&commit)?,
        },
        // Nothing to compare with: better to ask about every CI file there is.
        // (A deleted one cannot be noticed then.)
        None => repo.tracked_files()?,
    };
    Ok(files.into_iter().filter(|file| is_ci_file(file)).collect())
}

/// The commit that created the task; `None` when this branch does not have it.
fn start_of_task(repo: &Repo, store: &TaskStore) -> Result<Option<String>, GitError> {
    let description = store.description_file();
    let Ok(relative) = description.strip_prefix(repo.root()) else {
        return Ok(None);
    };
    repo.find_commit_adding(&harness_platform::path::slashed(relative))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_of_many_ci_services_are_recognised() {
        for path in [
            ".github/workflows/ci.yml",
            ".github/actions/build/action.yml",
            "services/app/.github/workflows/release.yaml",
            ".GitHub/Workflows/ci.yml",
            ".gitlab-ci.yml",
            ".gitlab/ci/test.yml",
            "ci/build.gitlab-ci.yml",
            "ci/setup/action.yml",
            ".circleci/config.yml",
            "Jenkinsfile",
            "deploy/Jenkinsfile.release",
            "azure-pipelines.yml",
            "azure-pipelines-nightly.yaml",
            "bitbucket-pipelines.yml",
            ".travis.yml",
            "cloudbuild.yaml",
        ] {
            assert!(is_ci_file(path), "{path}");
        }
    }

    #[test]
    fn other_files_are_not_ci_settings() {
        for path in [
            "src/main.rs",
            ".github/ISSUE_TEMPLATE/bug.yml",
            ".github/pull_request_template.md",
            "workflows/order.py",
            "github/workflows/ci.yml",
            "docs/ci.yml",
            "scripts/check.sh",
        ] {
            assert!(!is_ci_file(path), "{path}");
        }
    }

    #[test]
    fn a_state_without_ci_changes_does_not_mention_them() {
        let state = TaskState::new("task-001", crate::task::scenario::Workflow::Task, 5);

        let json = serde_json::to_string(&state).unwrap();

        assert!(!json.contains("ci_review"), "{json}");
        assert_eq!(serde_json::from_str::<TaskState>(&json).unwrap(), state);
    }
}
