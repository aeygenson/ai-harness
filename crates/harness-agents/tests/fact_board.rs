//! The fact board through the whole run loop: a fact from one role's handoff
//! reaches a later role's prompt, and only when `harness.toml` switches it on.
// Integration tests are always built with `cfg(test)`. Saying it here lets
// clippy accept `.unwrap()` in the helper functions too (clippy.toml).
#![cfg(test)]

use std::collections::BTreeMap;
use std::fs;
use std::future::Future;
use std::sync::Mutex;

use harness_core::config::Config;
use harness_core::git::Repo;
use harness_core::skills::Skills;
use harness_core::task::agent::{AgentOutcome, AgentRunner, RoleJob, RunEnd};
use harness_core::task::board::BoardChange;
use harness_core::task::handoff::{Handoff, NextStep, Role, Verdict};
use harness_core::task::orchestrator::{
    self, create_task, record_human_decision, HumanDecision, Project,
};
use harness_core::task::scenario::Workflow;
use harness_core::task::stop_request::StopRequest;
use harness_core::task::DEFAULT_MAX_ROUNDS;

/// An agent that always hands its work to the user, notes one fact as the
/// architect, and remembers the prompts it got.
#[derive(Debug, Default)]
struct NotingAgent {
    prompts: Mutex<Vec<String>>,
}

impl AgentRunner for NotingAgent {
    fn run(&self, job: &RoleJob) -> impl Future<Output = AgentOutcome> + Send {
        self.prompts.lock().unwrap().push(job.prompt.clone());
        let architect = job.role == Role::Architect;
        let handoff = Handoff {
            schema_version: 1,
            task_id: job.task_id.clone(),
            round: job.round,
            role: job.role,
            verdict: if architect {
                Verdict::Approved
            } else {
                Verdict::NeedsHuman
            },
            next_role: NextStep::To(Role::Human),
            summary: "done".into(),
            skills_used: vec![],
            files: vec![],
            issues: vec![],
            answer_to: None,
            board: if architect {
                vec![BoardChange::Add {
                    text: "Dates are kept in UTC.".into(),
                    source: "docs/design.md".into(),
                }]
            } else {
                vec![]
            },
        };
        fs::write(job.output_dir.join("notes.md"), "notes").unwrap();
        fs::write(
            job.output_dir.join("handoff.json"),
            handoff.to_json().unwrap(),
        )
        .unwrap();
        async {
            AgentOutcome {
                end: RunEnd::Succeeded,
                log: String::new(),
            }
        }
    }
}

/// Runs architect, developer and developer again with these settings, and
/// returns the prompts and the saved handoffs.
async fn run_with(settings: &str) -> (Vec<String>, Vec<Handoff>) {
    let dir = tempfile::tempdir().unwrap();
    let repo = Repo::init(dir.path()).unwrap();
    fs::write(dir.path().join("README.md"), "A parser\n").unwrap();
    repo.commit_all("first commit").unwrap();
    let (store, mut state) = create_task(
        &repo,
        "task-001",
        "Build a parser",
        Workflow::Task,
        DEFAULT_MAX_ROUNDS,
    )
    .unwrap();
    let config = Config::parse(settings).unwrap();
    let agent = NotingAgent::default();
    for step in 0..3 {
        if step > 0 {
            let go_on = HumanDecision {
                verdict: Verdict::Approved,
                next: NextStep::To(Role::Developer),
                notes: "Go on.",
                restore_to: None,
            };
            record_human_decision(&repo, &store, &mut state, go_on).unwrap();
        }
        let project = Project {
            config: &config,
            skills: &Skills::none(),
            agent_versions: &BTreeMap::new(),
            stop: &StopRequest::new(),
        };
        orchestrator::run_project(&repo, &store, &mut state, &agent, project)
            .await
            .unwrap();
    }
    (
        agent.prompts.into_inner().unwrap(),
        store.history().unwrap(),
    )
}

#[tokio::test]
async fn a_fact_reaches_every_later_role() {
    let (prompts, saved) = run_with("fact_board = true").await;

    assert_eq!(prompts.len(), 3);
    assert_eq!(saved[0].board.len(), 1);
    let fact = "#1 (architect, round 1) Dates are kept in UTC. [docs/design.md]";
    assert!(!prompts[0].contains("BEGIN BOARD"), "{}", prompts[0]);
    assert!(prompts[0].contains("- board: changes to the fact board"));
    assert!(prompts[1].contains(fact), "{}", prompts[1]);
    // Two steps later the handoff itself is no longer in the prompt.
    assert!(prompts[2].contains(fact), "{}", prompts[2]);
}

#[tokio::test]
async fn without_the_setting_the_board_is_neither_shown_nor_saved() {
    let (prompts, saved) = run_with("").await;

    assert_eq!(prompts.len(), 3);
    assert!(saved.iter().all(|handoff| handoff.board.is_empty()));
    for prompt in prompts {
        assert!(!prompt.contains("BEGIN BOARD"), "{prompt}");
        assert!(!prompt.contains("fact board"), "{prompt}");
    }
}
