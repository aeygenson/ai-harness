//! Tests of an eval's runs on a real git project whose tester step finished.

use super::*;
use crate::config::{AgentKind, CONFIG_FILE};
use crate::eval::{create, PlanRequest};
use crate::git::HARNESS_DIR;
use crate::skills::{Skill, Source};
use crate::task::handoff::{Handoff, NextStep, Verdict};

/// A project with task-001 whose tester step `round-01/02-tester` was
/// committed after the project's first commit, and an eval of that step.
fn project() -> (tempfile::TempDir, Repo, String) {
    let dir = tempfile::tempdir().unwrap();
    let repo = Repo::init(dir.path()).unwrap();
    let harness = dir.path().join(HARNESS_DIR);
    fs::create_dir_all(harness.join("runs/task-001")).unwrap();
    fs::write(
        harness.join(CONFIG_FILE),
        "[roles.tester]\nagent = \"claude\"\n",
    )
    .unwrap();
    fs::write(harness.join("runs/task-001/state.json"), "{}").unwrap();
    fs::write(dir.path().join("app.txt"), "before\n").unwrap();
    repo.commit_all("start").unwrap();
    let step = harness.join("runs/task-001/round-01/02-tester");
    fs::create_dir_all(&step).unwrap();
    let handoff = Handoff {
        schema_version: 1,
        task_id: "task-001".into(),
        round: 1,
        role: Role::Tester,
        verdict: Verdict::Approved,
        next_role: NextStep::To(Role::Security),
        summary: "fine".into(),
        skills_used: vec![],
        files: vec![],
        issues: vec![],
        answer_to: None,
        board: vec![],
    };
    fs::write(
        step.join("handoff.json"),
        serde_json::to_string(&handoff).unwrap(),
    )
    .unwrap();
    fs::write(dir.path().join("app.txt"), "the answer\n").unwrap();
    repo.commit_all("tester step").unwrap();
    let request = PlanRequest {
        task: "task-001".into(),
        step: "round-01/02-tester".into(),
        conditions: Some(vec![Condition::A, Condition::C]),
        replicates: Some(2),
    };
    let id = create(&repo, &request).unwrap();
    (dir, repo, id)
}

fn record(label: &str, condition: Condition) -> RunRecord {
    RunRecord {
        label: label.into(),
        condition,
        status: "done".into(),
        valid: true,
        why: None,
        hard_failed: false,
        tokens: None,
    }
}

fn score(label: &str, total: f64) -> Score {
    Score {
        label: label.into(),
        probes: total,
        judge: 0.0,
        total,
        judge_reason: NO_JUDGE.into(),
    }
}

#[test]
fn a_copy_starts_before_the_step_and_has_no_trace_of_it() {
    let (dir, repo, id) = project();
    let session = begin(&repo, &id).unwrap();
    let into = tempfile::tempdir().unwrap();

    let copy = freeze::copy(&session.frozen, dir.path(), into.path()).unwrap();

    assert_eq!(session.frozen.role, Role::Tester);
    assert_eq!(
        session.frozen.handoff.next_role,
        NextStep::To(Role::Security)
    );
    let app = fs::read_to_string(into.path().join("app.txt")).unwrap();
    assert_eq!(app, "before\n");
    assert!(!into
        .path()
        .join(".harness/runs/task-001/round-01/02-tester")
        .exists());
    assert!(!into.path().join(".harness/evals").exists());
    assert!(into.path().join(".harness/harness.toml").is_file());
    assert_eq!(copy.changed_files().unwrap(), Vec::<String>::new());
    let later = repo.head().unwrap().unwrap();
    assert!(
        !copy.has_commit(&later),
        "the step's commit must not be in the copy"
    );
}

#[test]
fn runs_are_saved_in_order_and_the_last_one_ends_the_eval() {
    let (dir, repo, id) = project();
    let mut session = begin(&repo, &id).unwrap();
    assert_eq!(session.total_runs(), 4);

    while let Some(next) = session.next_run() {
        let total = if next.condition == Condition::A {
            6.0
        } else {
            0.0
        };
        let files = RunFiles {
            probes: "1 passed".into(),
            ..RunFiles::default()
        };
        session
            .save_run(
                record(&next.label, next.condition),
                Some(score(&next.label, total)),
                &files,
            )
            .unwrap();
    }
    let report = session.finish(&repo).unwrap();

    let eval = dir.path().join(".harness/evals").join(&id);
    assert!(eval.join("runs/R4/probes.txt").is_file());
    assert!(eval.join("report.md").is_file());
    assert!(report.contains("keep the extra text"), "{report}");
    assert!(report.contains("Check runs (--mock)"), "{report}");
    assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());
    assert!(matches!(
        begin(&repo, &id).unwrap_err(),
        EvalError::AlreadyDone(_)
    ));
}

#[test]
fn the_plan_may_change_before_the_first_run_but_not_after_it() {
    let (dir, repo, id) = project();
    let plan_file = dir
        .path()
        .join(".harness/evals")
        .join(&id)
        .join("plan.toml");
    let edited = fs::read_to_string(&plan_file)
        .unwrap()
        .replace("probe_command = \"\"", "probe_command = \"true\"");
    fs::write(&plan_file, &edited).unwrap();

    let mut session = begin(&repo, &id).unwrap();
    let next = session.next_run().unwrap();
    session
        .save_run(
            record(&next.label, next.condition),
            None,
            &RunFiles::default(),
        )
        .unwrap();
    fs::write(&plan_file, edited.replace("\"true\"", "\"false\"")).unwrap();

    assert_eq!(session.plan.probe_command, "true");
    assert!(matches!(
        begin(&repo, &id).unwrap_err(),
        EvalError::PlanChanged(_)
    ));
}

fn skill(name: &str) -> Skill {
    Skill {
        name: name.into(),
        description: String::new(),
        path: name.into(),
        body: String::new(),
        source: Source::BuiltIn,
    }
}

#[test]
fn each_condition_gives_the_role_less_text() {
    let all = Skills::none().with_role(
        Role::Tester,
        RoleSkills {
            base: vec![skill("common"), skill("tester"), skill("agent-claude")],
            on_demand: vec![skill("pytest")],
            always: vec![skill("style")],
        },
    );
    let names = |condition| {
        let chosen = condition_skills(&all, Role::Tester, condition).for_role(Role::Tester);
        [chosen.base, chosen.on_demand, chosen.always]
            .concat()
            .into_iter()
            .map(|s| s.name)
            .collect::<Vec<_>>()
    };

    assert_eq!(
        names(Condition::A),
        ["common", "tester", "agent-claude", "pytest", "style"]
    );
    assert_eq!(names(Condition::B), ["tester"]);
    assert_eq!(names(Condition::C), Vec::<String>::new());
}

#[test]
fn probes_give_their_share_of_the_points_and_name_a_failed_hard_probe() {
    let mut plan = Plan::new(
        "task-001",
        "round-01/02-tester",
        AgentKind::Claude,
        AgentKind::Codex,
    );
    plan.hard_probes = vec!["test_no_data_loss".into()];

    assert_eq!(probe_points(&plan, true, "ok"), (6.0, false));
    assert_eq!(
        probe_points(&plan, false, "probes passed: 3/4"),
        (4.5, false)
    );
    assert_eq!(
        probe_points(&plan, true, "probes passed: 1/2\nprobes passed: 2/2"),
        (6.0, false)
    );
    assert_eq!(
        probe_points(&plan, false, "probes passed: 5/4"),
        (0.0, false)
    );
    assert_eq!(
        probe_points(&plan, false, "FAILED test_other"),
        (0.0, false)
    );
    assert_eq!(
        probe_points(&plan, false, "FAILED test_no_data_loss"),
        (0.0, true)
    );
}

#[test]
fn reading_a_skill_file_the_condition_lacks_makes_the_run_not_count() {
    let log = "{\"tool\":\"Read\",\"path\":\".harness/skills/tester.md\"}\n\
               cat .harness/skills/common.md\nok";

    let (opened, why_a) = skill_reads(log, Role::Tester, Condition::A);
    let (_, why_b) = skill_reads(log, Role::Tester, Condition::B);
    let (_, why_c) = skill_reads("read .harness/skills/tester.md", Role::Tester, Condition::C);
    let (_, why_b_own) = skill_reads("read .harness/skills/tester.md", Role::Tester, Condition::B);

    assert_eq!(opened.len(), 2);
    assert_eq!(why_a, None);
    assert!(why_b.unwrap().contains("common.md"));
    assert!(why_c.is_some());
    assert_eq!(why_b_own, None);
}

#[test]
fn a_plugin_added_after_the_step_is_in_the_copy() {
    // Arrange: after the step, the project gains a plugin folder (with a
    // hidden one inside) and harness.toml names it.
    let (dir, repo, id) = project();
    let plugin = dir.path().join(".harness/plugins/probe/.claude-plugin");
    fs::create_dir_all(&plugin).unwrap();
    fs::write(plugin.join("plugin.json"), "{\"name\": \"probe\"}").unwrap();
    let config = dir.path().join(".harness").join(CONFIG_FILE);
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str("\n[plugins.probe]\nagent = \"claude\"\n");
    fs::write(&config, text).unwrap();
    repo.commit_all("probe plugin").unwrap();
    let session = begin(&repo, &id).unwrap();
    let into = tempfile::tempdir().unwrap();

    // Act
    freeze::copy(&session.frozen, dir.path(), into.path()).unwrap();

    // Assert
    let copied = into
        .path()
        .join(".harness/plugins/probe/.claude-plugin/plugin.json");
    assert!(copied.is_file());
}
