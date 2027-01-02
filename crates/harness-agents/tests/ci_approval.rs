//! Changes to CI settings wait for the user's approval: the whole run loop
//! with the mock agent (see `harness_core::task::ci_review`).
// Integration tests are always built with `cfg(test)`. Saying it here lets
// clippy accept `.unwrap()` in the helper functions too (clippy.toml).
#![cfg(test)]

use std::fs;

use harness_agents::{MockAgent, MockStep};
use harness_core::git::Repo;
use harness_core::task::handoff::{NextStep, Role, Verdict};
use harness_core::task::orchestrator::{
    self, ask_for_rethink, create_task, record_human_decision, HumanDecision, StopReason,
};
use harness_core::task::scenario::Workflow;
use harness_core::task::store::TaskStore;
use harness_core::task::{Stage, TaskState, WaitReason, DEFAULT_MAX_ROUNDS};
use tempfile::TempDir;

const WORKFLOW: &str = ".github/workflows/ci.yml";
const TO_ARCHITECT: NextStep = NextStep::To(Role::Architect);
const TO_DEVELOPER: NextStep = NextStep::To(Role::Developer);

/// A project that already has CI, with a task at the developer.
struct Project {
    dir: TempDir,
    repo: Repo,
    store: TaskStore,
    state: TaskState,
}

impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        fs::create_dir_all(dir.path().join(".github/workflows")).unwrap();
        fs::write(dir.path().join(WORKFLOW), "on: push\n").unwrap();
        repo.commit_all("first").unwrap();
        let (store, mut state) = create_task(
            &repo,
            "task-001",
            "Build a parser",
            Workflow::Task,
            DEFAULT_MAX_ROUNDS,
        )
        .unwrap();
        state.stage = Stage::Working(Role::Developer);
        Self {
            dir,
            repo,
            store,
            state,
        }
    }

    async fn run(&mut self, agent: &MockAgent) -> StopReason {
        orchestrator::run(&self.repo, &self.store, &mut self.state, agent)
            .await
            .unwrap()
    }

    fn decide(&mut self, verdict: Verdict, next: NextStep) {
        let decision = HumanDecision {
            verdict,
            next,
            notes: "My decision.",
            restore_to: None,
        };
        record_human_decision(&self.repo, &self.store, &mut self.state, decision).unwrap();
        assert_eq!(self.repo.changed_files().unwrap(), Vec::<String>::new());
    }

    /// The state as another program reads it from the disk.
    fn saved(&self) -> TaskState {
        TaskStore::open(&self.repo.runs_dir(), "task-001")
            .unwrap()
            .1
    }
}

/// The developer hands over finished work with `files` written.
fn develop(files: &[(&str, &str)]) -> MockStep {
    MockStep::finish_writing(Verdict::Approved, TO_ARCHITECT, files)
}

fn approve(next: Role) -> MockStep {
    MockStep::finish(Verdict::Approved, NextStep::To(next))
}

fn waits(next: NextStep) -> StopReason {
    StopReason::WaitingForHuman(WaitReason::ApproveCiChange(next))
}

#[tokio::test]
async fn a_changed_workflow_waits_for_the_user_and_goes_on_once_approved() {
    let mut project = Project::new();
    let agent = MockAgent::new()
        .then(
            Role::Developer,
            develop(&[
                ("src/a.rs", "a\n"),
                (WORKFLOW, "on: [push, pull_request]\n"),
            ]),
        )
        .then(Role::Architect, approve(Role::Tester))
        .then(Role::Tester, approve(Role::Human));

    let stop = project.run(&agent).await;

    // No other role started, and the change is listed and committed.
    assert_eq!(stop, waits(TO_ARCHITECT));
    assert_eq!(agent.calls(), [Role::Developer]);
    assert_eq!(project.state.ci_review.waiting_files, [WORKFLOW]);
    assert_eq!(project.saved(), project.state);
    assert_eq!(project.repo.changed_files().unwrap(), Vec::<String>::new());

    project.decide(Verdict::Approved, TO_ARCHITECT);
    assert_eq!(project.state.ci_review.waiting_files, [""; 0]);
    project.run(&agent).await;

    // The approved change is not asked about again.
    assert_eq!(agent.calls()[1..3], [Role::Architect, Role::Tester]);
}

#[tokio::test]
async fn work_without_ci_changes_does_not_wait() {
    let mut project = Project::new();
    let agent = MockAgent::new()
        .then(Role::Developer, develop(&[("src/a.rs", "a\n")]))
        .then(Role::Architect, approve(Role::Tester));

    project.run(&agent).await;

    assert_eq!(agent.calls()[..2], [Role::Developer, Role::Architect]);
}

#[tokio::test]
async fn a_refused_change_that_is_taken_back_needs_no_approval() {
    let mut project = Project::new();
    let agent = MockAgent::new()
        .then(Role::Developer, develop(&[(WORKFLOW, "on: never\n")]))
        .then(Role::Developer, develop(&[(WORKFLOW, "on: push\n")]))
        .then(Role::Architect, approve(Role::Tester));
    assert_eq!(project.run(&agent).await, waits(TO_ARCHITECT));

    project.decide(Verdict::Rejected, TO_DEVELOPER);
    project.run(&agent).await;

    assert_eq!(
        agent.calls()[..3],
        [Role::Developer, Role::Developer, Role::Architect]
    );
}

#[tokio::test]
async fn a_refused_change_that_stays_is_asked_about_again() {
    let mut project = Project::new();
    let agent = MockAgent::new()
        .then(Role::Developer, develop(&[(WORKFLOW, "on: never\n")]))
        .then(Role::Developer, develop(&[("src/a.rs", "a\n")]));
    project.run(&agent).await;

    project.decide(Verdict::Rejected, TO_DEVELOPER);

    assert_eq!(project.run(&agent).await, waits(TO_ARCHITECT));
    assert_eq!(project.state.ci_review.waiting_files, [WORKFLOW]);
}

#[tokio::test]
async fn a_change_after_an_approval_needs_a_new_one() {
    let mut project = Project::new();
    let agent = MockAgent::new()
        .then(Role::Developer, develop(&[(WORKFLOW, "on: never\n")]))
        .then(
            Role::Architect,
            MockStep::finish(Verdict::Rejected, TO_DEVELOPER),
        )
        .then(
            Role::Developer,
            develop(&[(".gitlab-ci.yml", "test: {}\n")]),
        );
    project.run(&agent).await;

    project.decide(Verdict::Approved, TO_ARCHITECT);

    assert_eq!(project.run(&agent).await, waits(TO_ARCHITECT));
    // Only the new change: the approved one is settled.
    assert_eq!(project.state.ci_review.waiting_files, [".gitlab-ci.yml"]);
}

#[tokio::test]
async fn a_deleted_workflow_needs_approval_too() {
    let mut project = Project::new();
    fs::remove_file(project.dir.path().join(WORKFLOW)).unwrap();
    project.repo.commit_all("ci removed").unwrap();
    let agent = MockAgent::new().then(Role::Developer, develop(&[("src/a.rs", "a\n")]));

    assert_eq!(project.run(&agent).await, waits(TO_ARCHITECT));
    assert_eq!(project.state.ci_review.waiting_files, [WORKFLOW]);
}

#[tokio::test]
async fn finishing_a_task_elsewhere_still_asks_about_ci() {
    let mut project = Project::new();
    let question = MockStep::finish_writing(
        Verdict::NeedsHuman,
        NextStep::To(Role::Human),
        &[(WORKFLOW, "on: never\n")],
    );
    let agent = MockAgent::new().then(Role::Developer, question);
    // The developer's own question comes first.
    assert_eq!(
        project.run(&agent).await,
        StopReason::WaitingForHuman(WaitReason::RoleAskedForHelp(Role::Developer))
    );

    project.decide(Verdict::Approved, NextStep::Done);
    let held = project.state.stage;
    assert_eq!(project.saved(), project.state);
    project.decide(Verdict::Approved, NextStep::Done);

    assert_eq!(
        held,
        Stage::WaitingForHuman(WaitReason::ApproveCiChange(NextStep::Done))
    );
    assert_eq!(project.state.stage, Stage::Done);
}

#[tokio::test]
async fn asking_for_another_approach_does_not_approve_the_change() {
    let mut project = Project::new();
    let agent = MockAgent::new().then(Role::Developer, develop(&[(WORKFLOW, "on: never\n")]));
    project.run(&agent).await;

    ask_for_rethink(&project.repo, &project.store, &mut project.state, "").unwrap();

    assert_eq!(project.state.stage, Stage::Working(Role::Architect));
    assert_eq!(project.state.ci_review.approved_commit, None);
}

#[tokio::test]
async fn the_round_limit_does_not_hide_the_question() {
    let mut project = Project::new();
    let agent = MockAgent::new()
        .then(Role::Developer, develop(&[(WORKFLOW, "on: never\n")]))
        .then(Role::Developer, develop(&[("src/a.rs", "a\n")]));
    project.run(&agent).await;
    project.state.max_rounds = project.state.round;
    project.decide(Verdict::Rejected, TO_DEVELOPER);
    assert_eq!(
        project.run(&agent).await,
        StopReason::WaitingForHuman(WaitReason::RoundLimitReached)
    );

    project.decide(Verdict::Approved, TO_ARCHITECT);

    assert_eq!(project.run(&agent).await, waits(TO_ARCHITECT));
    assert_eq!(agent.calls(), [Role::Developer, Role::Developer]);
}

#[tokio::test]
async fn restoring_older_code_does_not_approve_its_ci_settings() {
    let mut project = Project::new();
    let agent = MockAgent::new()
        .then(Role::Developer, develop(&[(WORKFLOW, "on: never\n")]))
        .then(Role::Developer, develop(&[(WORKFLOW, "on: [push]\n")]));
    project.run(&agent).await;
    let refused_step = project.store.steps().unwrap()[0].dir.clone();
    project.decide(Verdict::Rejected, TO_DEVELOPER);
    project.run(&agent).await;

    let decision = HumanDecision {
        verdict: Verdict::Approved,
        next: TO_ARCHITECT,
        notes: "Go on from there.",
        restore_to: Some(&refused_step),
    };
    record_human_decision(&project.repo, &project.store, &mut project.state, decision).unwrap();

    assert_eq!(project.run(&agent).await, waits(TO_ARCHITECT));
}

#[tokio::test]
async fn an_answer_held_up_by_the_question_still_reaches_the_role() {
    let mut project = Project::new();
    let question = MockStep::finish_writing(
        Verdict::NeedsHuman,
        NextStep::To(Role::Human),
        &[(WORKFLOW, "on: never\n")],
    );
    let agent = MockAgent::new()
        .then(Role::Developer, question)
        .then(Role::Tester, approve(Role::Security));
    project.run(&agent).await;
    let to_tester = NextStep::To(Role::Tester);
    let answer = |notes| HumanDecision {
        verdict: Verdict::Approved,
        next: to_tester,
        notes,
        restore_to: None,
    };
    let (repo, store) = (&project.repo, &project.store);

    record_human_decision(repo, store, &mut project.state, answer("Use port 8080.")).unwrap();
    assert_eq!(
        project.state.stage,
        Stage::WaitingForHuman(WaitReason::ApproveCiChange(to_tester))
    );
    record_human_decision(repo, store, &mut project.state, answer("CI is fine.")).unwrap();
    project.run(&agent).await;

    let prompt = &agent.prompts()[1];
    assert!(prompt.contains("CI is fine."), "{prompt}");
    assert!(prompt.contains("Use port 8080."), "{prompt}");
}

#[tokio::test]
async fn the_users_own_staged_edit_does_not_hide_or_repeat_the_question() {
    let mut project = Project::new();
    let agent = MockAgent::new().then(
        Role::Developer,
        MockStep::finish_writing(
            Verdict::NeedsHuman,
            NextStep::To(Role::Human),
            &[(WORKFLOW, "on: never\n")],
        ),
    );
    project.run(&agent).await;
    // Staged, not committed: the change is still in the last commit.
    fs::write(project.dir.path().join(WORKFLOW), "on: push\n").unwrap();
    let added = std::process::Command::new("git")
        .current_dir(project.dir.path())
        .args(["add", WORKFLOW])
        .status()
        .unwrap();
    assert!(added.success());
    let done = HumanDecision {
        verdict: Verdict::Approved,
        next: NextStep::Done,
        notes: "Done.",
        restore_to: None,
    };
    let (repo, store) = (&project.repo, &project.store);

    record_human_decision(repo, store, &mut project.state, done).unwrap();
    let held = project.state.stage;
    record_human_decision(repo, store, &mut project.state, done).unwrap();

    assert_eq!(
        held,
        Stage::WaitingForHuman(WaitReason::ApproveCiChange(NextStep::Done))
    );
    assert_eq!(project.state.stage, Stage::Done);
}

#[tokio::test]
async fn sending_work_back_past_the_developer_asks_about_ci_first() {
    let mut project = Project::new();
    let question = MockStep::finish_writing(
        Verdict::NeedsHuman,
        NextStep::To(Role::Human),
        &[(WORKFLOW, "on: never\n")],
    );
    let agent = MockAgent::new().then(Role::Developer, question);
    project.run(&agent).await;
    let to_tester = NextStep::To(Role::Tester);

    project.decide(Verdict::Rejected, to_tester);

    assert_eq!(project.run(&agent).await, waits(to_tester));
    // Refusing the change itself does not ask again at once, and the refused
    // plan is not passed on.
    project.decide(Verdict::Rejected, TO_DEVELOPER);
    assert_eq!(project.state.stage, Stage::Working(Role::Developer));
    let last = project.store.steps().unwrap().pop().unwrap();
    assert_eq!(last.handoff.summary, "My decision.");
}
