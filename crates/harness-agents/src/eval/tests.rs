//! Tests of check runs on a real project whose tester step really ran.

use harness_core::eval::plan::Condition;
use harness_core::eval::{self, PlanRequest};
use harness_core::task::handoff::{NextStep, Role, Verdict};
use harness_core::task::orchestrator::create_task_anyway;
use harness_core::task::scenario::Workflow;
use harness_core::task::DEFAULT_MAX_ROUNDS;

use super::*;

/// A project with its own tester and common skills, and task-001 whose
/// tester step `round-01/01-tester` was run by the mock and committed.
async fn project() -> (tempfile::TempDir, Repo) {
    let dir = tempfile::tempdir().unwrap();
    let repo = Repo::init(dir.path()).unwrap();
    let harness = dir.path().join(HARNESS_DIR);
    fs::create_dir_all(harness.join("skills")).unwrap();
    fs::write(
        harness.join("harness.toml"),
        "[roles.tester]\nagent = \"claude\"\n",
    )
    .unwrap();
    for (name, text) in [("tester", "TESTER-SKILL-TEXT"), ("common", "COMMON-TEXT")] {
        fs::write(
            harness.join("skills").join(format!("{name}.md")),
            format!("---\ndescription: {name} for the test\n---\n{text}\n"),
        )
        .unwrap();
    }
    fs::write(dir.path().join("app.txt"), "app\n").unwrap();
    repo.commit_all("start").unwrap();
    let (store, mut state) = create_task_anyway(
        &repo,
        "task-001",
        "Check the app",
        Workflow::Task,
        DEFAULT_MAX_ROUNDS,
    )
    .unwrap();
    store
        .save_stage(&mut state, Stage::Working(Role::Tester))
        .unwrap();
    repo.commit_all("tester next").unwrap();
    let agent = MockAgent::new().then(
        Role::Tester,
        MockStep::finish(Verdict::Approved, NextStep::To(Role::Security)),
    );
    let stop = StopRequest::new();
    stop.toggle_after_step();
    let watched = Watched::for_repo(&repo).unwrap();
    let setup = RunSetup {
        skills: &Skills::none(),
        watched: &watched,
        agents: AgentFacts {
            config: None,
            versions: &BTreeMap::new(),
        },
        stop: &stop,
    };
    orchestrator::run_watching(&repo, &store, &mut state, &agent, setup)
        .await
        .unwrap();
    (dir, repo)
}

fn plan(repo: &Repo, conditions: Vec<Condition>) -> String {
    let request = PlanRequest {
        task: "task-001".into(),
        step: "round-01/01-tester".into(),
        conditions: Some(conditions),
        replicates: Some(2),
    };
    eval::create(repo, &request).unwrap()
}

#[tokio::test]
async fn check_runs_score_the_probes_and_end_with_a_report() {
    // Arrange: probes that pass, so every run gets the probe points.
    let (dir, repo) = project().await;
    let id = plan(&repo, vec![Condition::A, Condition::C]);
    let eval_dir = dir.path().join(".harness/evals").join(&id);
    let plan_file = eval_dir.join("plan.toml");
    let text = fs::read_to_string(&plan_file).unwrap();
    fs::write(
        &plan_file,
        text.replace("probe_command = \"\"", "probe_command = \"git --version\""),
    )
    .unwrap();
    let mut lines = Vec::new();

    // Act
    let report = run_mock(&repo, &id, |line| lines.push(line.to_string()))
        .await
        .unwrap();

    // Assert
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert!(
        lines.iter().all(|line| line.ends_with(": done")),
        "{lines:?}"
    );
    assert!(report.contains("State: done"), "{report}");
    assert!(report.contains("| R4 |"), "{report}");
    assert!(report.contains("remove the extra text"), "{report}");
    let probes = fs::read_to_string(eval_dir.join("runs/R1/probes.txt")).unwrap();
    assert!(probes.contains("git version"), "{probes}");
    assert!(eval_dir.join("runs/R1/handoff.json").is_file());
    assert!(eval_dir.join("report.md").is_file());
    assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());
    let again = run_mock(&repo, &id, |_| {}).await.unwrap_err();
    assert!(again.contains("is done"), "{again}");
}

#[tokio::test]
async fn each_condition_gives_the_role_its_own_text() {
    let (dir, repo) = project().await;
    let id = plan(&repo, vec![Condition::A, Condition::B, Condition::C]);
    let session = session::begin(&repo, &id).unwrap();
    let mut prompts = Vec::new();

    for condition in [Condition::A, Condition::B, Condition::C] {
        let agent = MockAgent::new().then(
            Role::Tester,
            MockStep::finish(Verdict::Approved, NextStep::To(Role::Security)),
        );
        let next = NextRun {
            label: "R1".into(),
            condition,
        };
        let (record, _, _) = one_run(&session, dir.path(), &next, &agent).await.unwrap();
        assert_eq!(record.status, "done", "{record:?}");
        prompts.push(agent.prompts().concat());
    }

    let has = |prompt: &String| {
        (
            prompt.contains("TESTER-SKILL-TEXT"),
            prompt.contains("COMMON-TEXT"),
        )
    };
    assert_eq!(has(&prompts[0]), (true, true), "A: everything");
    assert_eq!(has(&prompts[1]), (true, false), "B: only the role's skill");
    assert_eq!(has(&prompts[2]), (false, false), "C: no skills");
}

#[tokio::test]
async fn a_failing_probe_gives_no_points() {
    let (dir, repo) = project().await;
    let id = plan(&repo, vec![Condition::A, Condition::C]);
    let plan_file = dir
        .path()
        .join(".harness/evals")
        .join(&id)
        .join("plan.toml");
    let text = fs::read_to_string(&plan_file).unwrap();
    fs::write(
        &plan_file,
        text.replace(
            "probe_command = \"\"",
            "probe_command = \"git no-such-command\"",
        ),
    )
    .unwrap();
    let session = session::begin(&repo, &id).unwrap();
    let agent = MockAgent::new().then(
        Role::Tester,
        MockStep::finish(Verdict::Approved, NextStep::To(Role::Security)),
    );
    let next = session.next_run().unwrap();

    let (_, score, files) = one_run(&session, dir.path(), &next, &agent).await.unwrap();

    assert_eq!(score.probes, 0.0);
    assert!(files.probes.contains("no-such-command"), "{}", files.probes);
}
