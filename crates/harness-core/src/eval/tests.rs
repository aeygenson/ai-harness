//! Tests of planning, listing and reporting an eval in a real git project.

use super::*;
use crate::config::CONFIG_FILE;

/// A project whose tester runs on Claude, with task-001 whose step
/// `round-01/02-tester` finished.
fn project() -> (tempfile::TempDir, Repo) {
    let dir = tempfile::tempdir().unwrap();
    let repo = Repo::init(dir.path()).unwrap();
    let harness = dir.path().join(HARNESS_DIR);
    let step = harness.join("runs/task-001/round-01/02-tester");
    fs::create_dir_all(&step).unwrap();
    fs::write(
        harness.join(CONFIG_FILE),
        "[roles.tester]\nagent = \"claude\"\n",
    )
    .unwrap();
    fs::write(harness.join("runs/task-001/state.json"), "{}").unwrap();
    fs::write(step.join("handoff.json"), "{}").unwrap();
    repo.commit_all("task").unwrap();
    (dir, repo)
}

fn request(step: &str) -> PlanRequest {
    PlanRequest {
        task: "task-001".to_string(),
        step: step.to_string(),
        conditions: None,
        replicates: None,
    }
}

#[test]
fn a_planned_eval_is_committed_listed_and_reported() {
    let (dir, repo) = project();

    let id = create(&repo, &request("round-01/02-tester")).unwrap();
    let text = report(&repo, &id).unwrap();

    assert_eq!(id, "eval-001");
    let plan = fs::read_to_string(dir.path().join(".harness/evals/eval-001/plan.toml")).unwrap();
    assert!(
        plan.contains("agent = \"claude\"\njudge = \"codex\""),
        "{plan}"
    );
    assert_eq!(
        list(&repo),
        [EvalInfo {
            id: "eval-001".into(),
            what: "task-001 round-01/02-tester".into(),
            stage: Stage::Planned,
        }]
    );
    assert!(text.contains("No runs yet (9 planned)"), "{text}");
    assert_eq!(
        repo.changed_files().unwrap(),
        Vec::<String>::new(),
        "all committed"
    );
    assert_eq!(
        create(&repo, &request("round-01/02-tester")).unwrap(),
        "eval-002"
    );
}

#[test]
fn a_step_that_is_not_there_or_not_a_step_is_refused() {
    let (_dir, repo) = project();

    for step in [
        "round-01/01-architect",
        "round-01/../../x",
        "02-tester",
        "round-01/02-human",
    ] {
        let error = create(&repo, &request(step)).unwrap_err();
        assert!(matches!(error, EvalError::NoStep { .. }), "{step}: {error}");
    }
    let mut other = request("round-01/02-tester");
    other.task = "task-009".into();
    assert!(matches!(create(&repo, &other), Err(EvalError::NoTask(_))));
}

#[test]
fn values_out_of_range_are_refused_before_anything_is_written() {
    let (dir, repo) = project();
    let mut wrong = request("round-01/02-tester");
    wrong.replicates = Some(50);

    let error = create(&repo, &wrong).unwrap_err();

    assert!(matches!(error, EvalError::BadPlan(_)), "{error}");
    assert!(!dir.path().join(".harness/evals").exists());
}

#[test]
fn an_eval_id_must_look_like_one() {
    let (_dir, repo) = project();

    for id in ["eval-001", "../runs", "eval-", "eval-1x"] {
        assert!(
            matches!(report(&repo, id), Err(EvalError::NoEval(_))),
            "{id}"
        );
    }
}
