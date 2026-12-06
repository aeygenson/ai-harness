//! Tests of the Retro tab: generating a retrospective and applying its proposals.

use super::*;

/// The retrospective's agent: it writes its lessons, a skill and a task proposal.
#[expect(
    clippy::unnecessary_wraps,
    reason = "a fake must match the `RetroBuilder` function type"
)]
fn mock_retro(
    _: &harness_core::config::Config,
) -> Result<harness_agents::AnyAgent, harness_agents::build::BuildError> {
    use harness_agents::{AnyAgent, MockAgent, MockStep};
    let proposals = r#"{"proposals": [{
        "id": 1,
        "summary": "Teach the developer to check empty input",
        "reason": "task-001 failed on empty input",
        "skill": "empty-input",
        "content": "---\ndescription: Check empty input.\n---\nCheck it first.\n",
        "roles": [{"role": "developer", "list": "skills"}]
    }, {
        "id": 2,
        "summary": "Check formatting in CI",
        "reason": "task-001 was rejected for formatting",
        "task": "Add a CI step that checks formatting."
    }]}"#;
    Ok(AnyAgent::Mock(MockAgent::new().then(
        Role::Security,
        MockStep::WriteOutput(vec![
            ("retro.md".into(), "Went well: small steps.".into()),
            ("proposals.json".into(), proposals.into()),
        ]),
    )))
}

fn wait_retro(app: &mut App) {
    let start = Instant::now();
    while app.retro.as_ref().unwrap().is_generating() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "the retrospective did not finish"
        );
        std::thread::sleep(Duration::from_millis(20));
        app.tick();
    }
}

/// Shows the proposal, chooses it and applies it: a new skill given to the developer.
fn apply_the_proposal(app: &mut App, root: &Path, repo: &Repo) {
    // A proposal shows what it changes; chosen ones are applied after a question.
    click(app, "[ ] 1 Teach");
    let text = screen(app);
    assert!(
        text.contains("New file .harness/skills/empty-input.md"),
        "{text}"
    );
    assert!(text.contains("+ Check it first."), "{text}");
    key(app, KeyCode::Char(' '));
    assert!(screen(app).contains("[x] 1 Teach"));
    click(app, " Apply chosen (1) ");
    let text = screen(app);
    assert!(text.contains("new skill empty-input"), "{text}");
    assert!(
        text.contains("empty-input is given to: developer"),
        "{text}"
    );
    key(app, KeyCode::Enter);
    assert!(app
        .message
        .as_ref()
        .unwrap()
        .text
        .starts_with("Applied and committed: 1."));
    assert!(root.join(".harness/skills/empty-input.md").is_file());
    assert!(config(root).roles[&Role::Developer]
        .skills
        .contains(&"empty-input".to_string()));
    assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());
    let text = screen(app);
    assert!(text.contains("✓   1 Teach"), "{text}");
    assert!(text.contains("✓ Applied: the skill empty-input"), "{text}");
    key(app, KeyCode::Char(' '));
    assert_eq!(
        app.message.as_ref().unwrap().text,
        "This proposal is already applied"
    );
}

/// A task proposal shows its text; applying it creates a task for the team.
fn apply_the_task(app: &mut App, root: &Path, repo: &Repo) {
    click(app, "[ ] 2 Check");
    let text = screen(app);
    assert!(text.contains("New task for the team:"), "{text}");
    assert!(
        text.contains("Add a CI step that checks formatting."),
        "{text}"
    );
    key(app, KeyCode::Char(' '));
    click(app, " Apply chosen (1) ");
    let text = screen(app);
    assert!(text.contains("a new task for the team"), "{text}");
    key(app, KeyCode::Enter);
    let (message, problem) = shown(app);
    assert!(
        !problem && message.starts_with("Applied and committed: 2."),
        "{message}"
    );
    let task = fs::read_to_string(root.join(".harness/runs/task-002/task.md")).unwrap();
    assert!(
        task.contains("Add a CI step that checks formatting."),
        "{task}"
    );
    assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());
    let text = screen(app);
    assert!(
        text.contains("✓ Applied: a task for the team was created"),
        "{text}"
    );
}

#[test]
fn a_retrospective_is_generated_edited_and_its_proposals_applied() {
    let env = Env::new();
    let (root, mut app) = empty_project(&env);
    app.retro_builder = mock_retro;
    let repo = Repo::open(&root).unwrap();
    key(&mut app, KeyCode::Char('6'));
    let text = screen(&mut app);
    assert!(text.contains("No retrospectives yet."), "{text}");
    assert!(text.contains(" Generate "), "{text}");
    // The tab says which project the retrospectives are of.
    assert!(text.contains("Retrospectives · fresh"), "{text}");

    // «Generate» first asks about the open project; Esc changes nothing.
    click(&mut app, " Generate ");
    let text = screen(&mut app);
    assert!(
        text.contains("Make a retrospective of the project «fresh»?"),
        "{text}"
    );
    key(&mut app, KeyCode::Esc);
    assert!(app.form.is_none());
    assert!(!app.retro.as_ref().unwrap().is_generating());

    // Without tasks there is nothing to learn from.
    click(&mut app, " Generate ");
    key(&mut app, KeyCode::Enter);
    wait_retro(&mut app);
    let (message, problem) = shown(&app);
    assert!(
        problem && message.contains("there are no tasks yet"),
        "{message}"
    );

    orchestrator::create_task(&repo, "task-001", "Build a parser", Workflow::Task, 5).unwrap();
    click(&mut app, " Generate ");
    key(&mut app, KeyCode::Enter);
    assert!(app.retro.as_ref().unwrap().is_generating());
    key(&mut app, KeyCode::Char('q'));
    assert!(!app.quit);
    assert!(app
        .message
        .as_ref()
        .unwrap()
        .text
        .contains("agent is still working"));
    // The roles wait for the retrospective.
    app.tab = Tab::Tasks;
    app.press(ButtonId::Send);
    assert!(app
        .message
        .as_ref()
        .unwrap()
        .text
        .contains("retrospective's agent is working"));
    app.tab = Tab::Retro;
    wait_retro(&mut app);
    assert_eq!(
        app.message.as_ref().unwrap().text,
        "Retrospective 001 is ready"
    );
    // The bell and the system notification say the same.
    assert_eq!(app.notice.as_deref(), Some("Retrospective 001 is ready"));
    assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());
    let text = screen(&mut app);
    assert!(text.contains("001  "), "{text}");
    assert!(text.contains("whole project"), "{text}");
    assert!(text.contains("Went well: small steps."), "{text}");
    assert!(text.contains("── Statistics ──"), "{text}");
    assert!(text.contains("[ ] 1 Teach the developer"), "{text}");

    apply_the_proposal(&mut app, &root, &repo);
    apply_the_task(&mut app, &root, &repo);

    // «Open in editor»: what the user writes there is committed.
    key(&mut app, KeyCode::Char('e'));
    let job = app.edit.take().unwrap();
    assert!(job.kind == EditKind::Retro && job.path.ends_with(".harness/retros/001/retro.md"));
    app.finish_edit(&job, Ok(()));
    assert_eq!(app.message.as_ref().unwrap().text, "Nothing changed");
    fs::write(&job.path, "Lesson: write tests first.").unwrap();
    app.finish_edit(&job, Ok(()));
    assert_eq!(
        app.message.as_ref().unwrap().text,
        "Retrospective 001 saved and committed"
    );
    assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());
    click(&mut app, "001  ");
    assert!(screen(&mut app).contains("Lesson: write tests first."));
}

#[test]
fn a_refused_check_is_shown_and_the_user_types_what_to_allow() {
    let env = Env::new();
    let (root, mut app) = empty_project(&env);
    let repo = Repo::open(&root).unwrap();
    // The security role (Claude Code) was refused `trivy fs .` in a failed
    // attempt of task-001.
    let (store, _) =
        orchestrator::create_task(&repo, "task-001", "Build a parser", Workflow::Task, 5).unwrap();
    let log = r#"{"type":"result","permission_denials":[{"tool_name":"Bash","tool_input":{"command":"trivy fs ."}}]}"#;
    store.save_failure_log(1, Role::Security, log).unwrap();
    repo.commit_all("task-001 failed").unwrap();
    harness_core::retro::ops::save_stats(&repo, None, Some(&config(&root))).unwrap();

    key(&mut app, KeyCode::Char('6'));
    app.retro.as_mut().unwrap().reload();
    let retro = app.retro.as_ref().unwrap().current().unwrap();
    let stats = retro.stats.as_deref().unwrap();
    assert!(
        stats.contains("| security | trivy fs . | 1 | task-001 |"),
        "{stats}"
    );

    // The form starts empty: nothing is filled in from what the agent tried.
    click(&mut app, " Allow a command ");
    let form = &app.form.as_ref().unwrap().1;
    assert_eq!(form.value(0), "");
    // A program that runs any code is refused; the form stays open.
    type_text(&mut app, "bash");
    key(&mut app, KeyCode::Enter);
    assert!(app.form.is_some());
    let error = app
        .form
        .as_ref()
        .unwrap()
        .1
        .error
        .clone()
        .unwrap_or_default();
    assert!(error.contains("bash can run any code"), "{error}");
    for _ in 0..4 {
        key(&mut app, KeyCode::Backspace);
    }
    type_text(&mut app, "trivy fs");
    key(&mut app, KeyCode::Enter);
    let (message, problem) = shown(&app);
    assert!(
        !problem && message == "The security role may now run «trivy fs»: saved and committed",
        "{message}"
    );
    assert_eq!(
        config(&root).roles[&Role::Security].extra_commands,
        ["trivy fs"]
    );
    assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());

    // «Take a command away» lists what is allowed and offers the first one,
    // as `harness allow-command security trivy fs --remove` does.
    click(&mut app, " Take a command away ");
    let form = &app.form.as_ref().unwrap().1;
    assert_eq!(form.value(0), "trivy fs");
    assert!(screen(&mut app).contains("may also run: trivy fs."));
    key(&mut app, KeyCode::Enter);
    let (message, problem) = shown(&app);
    assert!(
        !problem
            && message == "The security role may no longer run «trivy fs»: saved and committed",
        "{message}"
    );
    assert_eq!(
        config(&root).roles[&Role::Security].extra_commands,
        Vec::<String>::new()
    );
    assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());
    // Nothing left to take away: the key does nothing.
    key(&mut app, KeyCode::Char('d'));
    assert!(app.form.is_none());
}

#[test]
fn a_retrospective_of_one_task_counts_only_that_task() {
    let env = Env::new();
    let (root, mut app) = empty_project(&env);
    app.retro_builder = mock_retro;
    let repo = Repo::open(&root).unwrap();
    orchestrator::create_task(&repo, "task-001", "Build a parser", Workflow::Task, 5).unwrap();
    orchestrator::create_task(&repo, "task-002", "Write the docs", Workflow::Task, 5).unwrap();
    key(&mut app, KeyCode::Char('6'));

    // As `harness retro task-002 --suggest`: the task goes into the form.
    click(&mut app, " Generate ");
    assert!(screen(&mut app).contains("Only this task"));
    type_text(&mut app, "task-002");
    key(&mut app, KeyCode::Enter);
    wait_retro(&mut app);

    let (message, problem) = shown(&app);
    assert!(!problem, "{message}");
    let retro = app.retro.as_ref().unwrap().current().unwrap();
    let stats = retro.stats.as_deref().unwrap();
    assert!(stats.contains("task-002"), "{stats}");
    assert!(!stats.contains("task-001"), "{stats}");
}

#[test]
fn an_eval_is_planned_and_its_report_shown_as_with_the_command_line() {
    let env = Env::new();
    let (root, mut app) = empty_project(&env);
    let repo = Repo::open(&root).unwrap();
    orchestrator::create_task(&repo, "task-001", "Build a parser", Workflow::Task, 5).unwrap();
    let step = root.join(".harness/runs/task-001/round-01/01-architect");
    std::fs::create_dir_all(&step).unwrap();
    std::fs::write(step.join("handoff.json"), "{}").unwrap();
    repo.commit_all("task-001 designed").unwrap();
    key(&mut app, KeyCode::Char('6'));

    // No eval yet: «Eval results» says how to plan one.
    click(&mut app, " Eval results ");
    let (message, problem) = shown(&app);
    assert!(problem && message.contains("No evals yet"), "{message}");

    // As `harness eval plan task-001 --step round-01/01-architect --replicates 2`.
    click(&mut app, " Check skills ");
    type_text(&mut app, "task-001");
    key(&mut app, KeyCode::Tab);
    type_text(&mut app, "round-01/01-architect");
    key(&mut app, KeyCode::Tab);
    key(&mut app, KeyCode::Tab);
    key(&mut app, KeyCode::Backspace);
    type_text(&mut app, "2");
    key(&mut app, KeyCode::Enter);
    let (message, problem) = shown(&app);
    assert!(
        !problem && message.contains("Eval eval-001 planned"),
        "{message}"
    );
    assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());

    // As `harness eval show eval-001`: the newest is filled in.
    key(&mut app, KeyCode::Char('w'));
    assert_eq!(app.form.as_ref().unwrap().1.value(0), "eval-001");
    key(&mut app, KeyCode::Enter);
    let text = screen(&mut app);
    assert!(text.contains("No runs yet (6 planned)"), "{text}");
    key(&mut app, KeyCode::Enter);

    // As `harness eval run eval-001 --mock`: the step's handoff here is not
    // a real one, so the runs stop and say why.
    click(&mut app, " Run eval (check) ");
    assert_eq!(app.form.as_ref().unwrap().1.value(0), "eval-001");
    key(&mut app, KeyCode::Enter);
    wait_retro(&mut app);
    let (message, problem) = shown(&app);
    assert!(
        problem && message.contains("Eval eval-001 stopped") && message.contains("handoff.json"),
        "{message}"
    );
}
