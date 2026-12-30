//! Tests of check runs on a real project whose tester step really ran.

use harness_core::config::AgentKind;
use harness_core::eval::{self, PlanRequest};
use harness_core::task::board::BoardChange;
use harness_core::task::handoff::{NextStep, Role, Verdict};
use harness_core::task::orchestrator::create_task_anyway;
use harness_core::task::scenario::Workflow;
use harness_core::task::DEFAULT_MAX_ROUNDS;

use std::collections::BTreeMap;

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
        lines
            .iter()
            .all(|line| line.ends_with(": done, 6.0 points")),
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

/// The names of the skills a run's role had, from its manifest.
fn skills_of(files: &RunFiles) -> Vec<String> {
    let manifest: serde_json::Value = serde_json::from_str(&files.manifest).unwrap();
    manifest["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|stamp| stamp["name"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn each_condition_gives_the_role_its_own_text() {
    let (dir, repo) = project().await;
    let id = plan(&repo, vec![Condition::A, Condition::B, Condition::C]);
    let session = session::begin(&repo, &id).unwrap();
    let mut skills = Vec::new();

    for condition in [Condition::A, Condition::B, Condition::C] {
        let next = NextRun {
            label: "R1".into(),
            condition,
        };
        let mock = Agents::Mock { judge: None };
        let (record, _, files) = one_run(&session, dir.path(), &next, &mock).await.unwrap();
        assert_eq!(record.status, "done", "{record:?}");
        skills.push(skills_of(&files));
    }

    assert_eq!(
        skills[0],
        ["common", "tester", "agent-claude"],
        "A: everything"
    );
    assert_eq!(skills[1], ["tester"], "B: only the role's skill");
    assert_eq!(skills[2], Vec::<String>::new(), "C: no skills");
}

#[tokio::test]
async fn the_judge_scores_blind_and_a_bad_answer_makes_the_run_not_count() {
    let (dir, repo) = project().await;
    let id = plan(&repo, vec![Condition::A, Condition::C]);
    let session = session::begin(&repo, &id).unwrap();
    let next = session.next_run().unwrap();
    let judge = |text: &str| Agents::Mock {
        judge: Some(MockStep::WriteOutput(vec![(
            "score.json".into(),
            text.into(),
        )])),
    };

    let good = judge(r#"{"score": 3, "reason": "the tests are real"}"#);
    let (record, score, _) = one_run(&session, dir.path(), &next, &good).await.unwrap();
    assert!(record.valid, "{record:?}");
    assert_eq!(
        (score.judge, score.judge_reason.as_str()),
        (3.0, "the tests are real")
    );

    let bad = judge(r#"{"score": 9, "reason": "too generous"}"#);
    let (record, score, _) = one_run(&session, dir.path(), &next, &bad).await.unwrap();
    assert!(!record.valid);
    assert!(record.why.unwrap().contains("score from 0 to 4"));
    assert_eq!(score.judge, 0.0);
}

#[tokio::test]
async fn real_runs_need_a_probe_command_first() {
    let (_dir, repo) = project().await;
    let id = plan(&repo, vec![Condition::A, Condition::C]);

    let error = run(&repo, &id, &Agents::Live, |_| {}).await.unwrap_err();

    assert!(error.contains("fill in probe_command"), "{error}");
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
    let next = session.next_run().unwrap();

    let (_, score, files) = one_run(&session, dir.path(), &next, &Agents::Mock { judge: None })
        .await
        .unwrap();

    assert_eq!(score.probes, 0.0);
    assert!(files.probes.contains("no-such-command"), "{}", files.probes);
}

#[test]
fn the_condition_decides_about_the_board_only_in_an_eval_of_the_board() {
    let mut plan = Plan::new(
        "task-001",
        "round-01/01-tester",
        AgentKind::Claude,
        AgentKind::Codex,
    );
    assert!(board_for(&plan, Condition::A, true));
    assert!(!board_for(&plan, Condition::A, false));

    plan.conditions = vec![Condition::A, Condition::D];
    assert!(board_for(&plan, Condition::A, false));
    assert!(!board_for(&plan, Condition::D, true));
}

/// A project with task-001 whose developer noted a fact on the board and
/// whose tester step `round-01/02-tester` was then run by the mock.
async fn project_with_a_fact() -> (tempfile::TempDir, Repo) {
    let dir = tempfile::tempdir().unwrap();
    let repo = Repo::init(dir.path()).unwrap();
    let harness = dir.path().join(HARNESS_DIR);
    fs::create_dir_all(&harness).unwrap();
    // The setting is off: the condition switches the board on.
    fs::write(
        harness.join("harness.toml"),
        "[roles.developer]\nagent = \"claude\"\n[roles.tester]\nagent = \"claude\"\n",
    )
    .unwrap();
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
        .save_stage(&mut state, Stage::Working(Role::Developer))
        .unwrap();
    let developer = Handoff {
        schema_version: 1,
        task_id: "task-001".into(),
        round: 1,
        role: Role::Developer,
        verdict: Verdict::Approved,
        next_role: NextStep::To(Role::Architect),
        summary: "written".into(),
        skills_used: vec![],
        files: vec![],
        issues: vec![],
        answer_to: None,
        board: vec![BoardChange::Add {
            text: "Dates are in UTC.".into(),
            source: "app.txt".into(),
        }],
    };
    let noted = store.record(&mut state, &developer, "notes").unwrap();
    store.save_log(&noted, "Dates are in UTC.").unwrap();
    store
        .save_stage(&mut state, Stage::Working(Role::Tester))
        .unwrap();
    repo.commit_all("developer step").unwrap();
    let agent = MockAgent::new().then(
        Role::Tester,
        MockStep::finish(Verdict::Approved, NextStep::To(Role::Security)),
    );
    let stop = StopRequest::new();
    stop.toggle_after_step();
    let setup = RunSetup {
        skills: &Skills::none(),
        watched: &Watched::for_repo(&repo).unwrap(),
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

#[tokio::test]
async fn an_eval_of_the_board_runs_with_and_without_it() {
    let (dir, repo) = project_with_a_fact().await;
    let request = |step: &str| PlanRequest {
        task: "task-001".into(),
        step: step.into(),
        conditions: Some(vec![Condition::A, Condition::D]),
        replicates: Some(2),
    };
    // Nothing was on the board before the first step.
    let error = eval::create(&repo, &request("round-01/01-developer")).unwrap_err();
    assert!(error.to_string().contains("was empty before"), "{error}");
    let id = eval::create(&repo, &request("round-01/02-tester")).unwrap();
    let session = session::begin(&repo, &id).unwrap();

    for (condition, expected) in [(Condition::A, true), (Condition::D, false)] {
        let next = NextRun {
            label: "R1".into(),
            condition,
        };
        let into = tempfile::tempdir().unwrap();
        fresh_copy(&session, dir.path(), &next, into.path()).unwrap();
        let step = into
            .path()
            .join(".harness/runs/task-001/round-01/01-developer");
        let handoff = fs::read_to_string(step.join("handoff.json")).unwrap();
        assert_eq!(handoff.contains("UTC"), expected, "{condition}: {handoff}");
        assert!(!step.join("agent.log").exists());
    }

    let report = run_mock(&repo, &id, |_| {}).await.unwrap();

    assert!(report.contains("Conditions A, D"), "{report}");
    assert!(!report.contains("not counted"), "{report}");
    assert!(report.contains("- A against D:"), "{report}");
    assert!(report.contains("leave the fact board off"), "{report}");
}

#[test]
fn a_run_also_pays_for_the_attempts_refused_before_it() {
    let log = r#"{"type":"turn.completed","usage":{"input_tokens":100,"output_tokens":5}}"#;

    assert_eq!(run_tokens(log, &[], &[]), Some(105));
    // An older failure of the task is not this run's.
    assert_eq!(run_tokens(log, &[Some(7)], &[Some(40), Some(7)]), Some(145));
    assert_eq!(run_tokens(log, &[None], &[None, Some(40)]), Some(145));
    assert_eq!(run_tokens(log, &[], &[None]), None);
    assert_eq!(run_tokens("no usage", &[], &[]), None);
}
