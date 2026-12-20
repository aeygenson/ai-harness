//! Tests of the Roles tab: agents, models, levels and skills for each role.

use super::*;

#[test]
fn roles_get_agents_models_and_skills_and_are_saved() {
    let env = Env::new();
    let root = env.path("test");
    project(&root);
    let skills = root.join(".harness/skills");
    fs::create_dir_all(&skills).unwrap();
    fs::write(
        skills.join("rust-errors.md"),
        "---\ndescription: Errors with thiserror.\n---\nUse thiserror.\n",
    )
    .unwrap();
    fs::write(skills.join("broken.md"), "no header").unwrap();
    let mut app = env.app(&root);
    click(&mut app, "2 Roles");
    // Tall enough for the whole details panel under the list of agents.
    let text = screen_of_size(&mut app, 120, 40);
    for part in [
        "architect  claude",
        "retro      claude",
        "(•) claude",
        "( ) dsh",
        "(•) agent's default",
        "No list of claude's models yet",
        "[ ] rust-errors",
        "Errors with thiserror.",
        "the file has no description",
        "No MCP servers yet",
    ] {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }

    // The developer moves to codex with a model and a skill always in the prompt.
    click(&mut app, "developer  claude");
    click(&mut app, "( ) codex ");
    click(&mut app, "( ) other model…");
    fill(&mut app, "gpt-5.5");
    key(&mut app, KeyCode::Enter);
    click(&mut app, "[ ] rust-errors");
    click(&mut app, "[x] rust-errors");
    let text = screen(&mut app);
    assert!(text.contains("[■] rust-errors"), "{text}");
    assert!(text.contains("developer *codex"), "{text}");
    assert!(text.contains("Changes not saved"), "{text}");
    assert_eq!(
        config(&root).roles[&Role::Developer].agent,
        AgentKind::Claude,
        "not saved yet"
    );

    // Retro on another agent too.
    click(&mut app, "retro      claude");
    click(&mut app, "( ) antigravity");

    // Meanwhile the project was put on GitHub in the background.
    let path = root.join(".harness/harness.toml");
    let mut file = fs::read_to_string(&path).unwrap();
    file.push_str("\n[github]\nrepo = \"lisa/test\"\n");
    fs::write(&path, file).unwrap();

    click(&mut app, " Save ");
    let text = screen(&mut app);
    assert!(text.contains("Settings saved and committed"), "{text}");
    let saved = config(&root);
    assert_eq!(saved.github.unwrap().repo, "lisa/test", "kept");
    let developer = &saved.roles[&Role::Developer];
    assert_eq!(developer.agent, AgentKind::Codex);
    assert_eq!(developer.model.as_deref(), Some("gpt-5.5"));
    assert_eq!(developer.always_skills, ["rust-errors"]);
    assert_eq!(saved.retro.unwrap().agent, AgentKind::Antigravity);
    let changed = Repo::open(&root).unwrap().changed_files().unwrap();
    assert!(
        !changed.iter().any(|f| f.ends_with("harness.toml")),
        "committed: {changed:?}"
    );
    // The Tasks tab shows the new agent.
    key(&mut app, KeyCode::Char('1'));
    assert!(screen(&mut app).contains("developer  codex (gpt-5.5)"));
}

#[test]
fn gemini_is_not_offered_but_a_role_already_on_it_shows_it() {
    let env = Env::new();
    let root = env.path("test");
    project(&root);
    let mut app = env.app(&root);
    click(&mut app, "2 Roles");
    click(&mut app, "architect  claude");
    let text = screen_of_size(&mut app, 120, 40);
    assert!(text.contains("( ) antigravity"), "{text}");
    assert!(!text.contains("gemini"), "{text}");

    // A harness.toml written before Gemini was hidden keeps working.
    let path = root.join(".harness/harness.toml");
    let toml = fs::read_to_string(&path).unwrap().replacen(
        "[roles.architect]\nagent = \"claude\"",
        "[roles.architect]\nagent = \"gemini\"",
        1,
    );
    fs::write(&path, toml).unwrap();
    let mut app = env.app(&root);
    click(&mut app, "2 Roles");
    click(&mut app, "architect  gemini");
    let text = screen_of_size(&mut app, 120, 40);
    assert!(text.contains("(•) gemini"), "{text}");
}

#[test]
fn an_acp_agent_gets_its_command_on_the_roles_tab() {
    let env = Env::new();
    let root = env.path("test");
    project(&root);
    let mut app = env.app(&root);
    click(&mut app, "2 Roles");
    click(&mut app, "developer  claude");
    click(&mut app, "( ) acp ");
    let text = screen(&mut app);
    // No model or effort to choose: the agent uses its own.
    assert!(!text.contains("agent's default"), "{text}");
    assert!(text.contains("not set: click or Enter"), "{text}");

    click(&mut app, "not set: click or Enter");
    fill(&mut app, "opencode  acp");
    key(&mut app, KeyCode::Enter);
    assert!(screen(&mut app).contains("opencode acp"));
    click(&mut app, " Save ");

    let saved = config(&root);
    assert_eq!(saved.roles[&Role::Developer].agent, AgentKind::Acp);
    let acp = saved.acp.unwrap();
    assert_eq!(acp.command, "opencode");
    assert_eq!(acp.args, ["acp"]);
}

#[test]
fn a_role_gets_its_own_acp_profile_on_the_roles_tab() {
    let env = Env::new();
    let root = env.path("test");
    project(&root);
    let mut app = env.app(&root);
    click(&mut app, "2 Roles");
    click(&mut app, "architect  claude");
    click(&mut app, "( ) acp ");
    click(&mut app, "not set: click or Enter");
    fill(&mut app, "opencode acp");
    key(&mut app, KeyCode::Enter);
    assert!(screen(&mut app).contains("none: the common command"));

    // A secret is refused in the form, which stays open with the reason.
    click(&mut app, "none: the common command");
    key(&mut app, KeyCode::Tab);
    fill(&mut app, "KEY=secret:opencode");
    key(&mut app, KeyCode::Enter);
    let (_, form) = app.form.as_ref().expect("the form stays open");
    assert!(
        form.error.as_deref().unwrap_or("").contains("secrets"),
        "{:?}",
        form.error
    );
    fill(&mut app, "OPENCODE_CONFIG=/c/read.json");
    key(&mut app, KeyCode::Enter);
    assert!(screen(&mut app).contains("OPENCODE_CONFIG=/c/read.json"));
    click(&mut app, " Save ");

    let acp = config(&root).acp.unwrap();
    assert_eq!(acp.command, "opencode");
    let profile = &acp.roles[&Role::Architect];
    assert_eq!(profile.command, None);
    assert_eq!(profile.env["OPENCODE_CONFIG"], "/c/read.json");

    // Changing the common command keeps the role's profile.
    click(&mut app, "opencode acp");
    fill(&mut app, "opencode2 acp");
    key(&mut app, KeyCode::Enter);
    click(&mut app, " Save ");
    let acp = config(&root).acp.unwrap();
    assert_eq!(acp.command, "opencode2");
    assert!(acp.roles.contains_key(&Role::Architect));
}

#[test]
fn an_unchanged_profile_form_keeps_a_value_with_a_space() {
    let env = Env::new();
    let root = env.path("test");
    project(&root);
    let path = root.join(".harness/harness.toml");
    let toml = fs::read_to_string(&path).unwrap().replacen(
        "[roles.architect]\nagent = \"claude\"",
        "[roles.architect]\nagent = \"acp\"",
        1,
    );
    let toml = format!(
        "{toml}\n[acp]\ncommand = \"opencode\"\nargs = [\"acp\"]\n\n\
         [acp.roles.architect]\nenv = {{ OPENCODE_CONFIG = \"/a b/read.json\" }}\n"
    );
    fs::write(&path, toml).unwrap();
    let mut app = env.app(&root);
    click(&mut app, "2 Roles");
    click(&mut app, "architect  acp");

    click(&mut app, "OPENCODE_CONFIG=/a b/read.json");
    key(&mut app, KeyCode::Enter);

    assert!(app.form.is_none(), "the form took the unchanged lines");
    let acp = config(&root).acp.unwrap();
    assert_eq!(
        acp.roles[&Role::Architect].env["OPENCODE_CONFIG"],
        "/a b/read.json"
    );
    let roles = app.roles.as_ref().unwrap();
    assert!(!roles.changed(), "nothing to save");
}

#[test]
fn settings_that_fail_the_checks_are_not_saved() {
    let env = Env::new();
    let root = env.path("test");
    project(&root);
    let skills = root.join(".harness/skills");
    fs::create_dir_all(&skills).unwrap();
    fs::write(skills.join("broken.md"), "no header").unwrap();
    let before = fs::read_to_string(root.join(".harness/harness.toml")).unwrap();
    let mut app = env.app(&root);
    key(&mut app, KeyCode::Char('2'));
    click(&mut app, "[ ] broken");
    click(&mut app, " Save ");
    let (text, error) = shown(&app);
    assert!(error, "{text}");
    assert_eq!(
        fs::read_to_string(root.join(".harness/harness.toml")).unwrap(),
        before
    );

    // Quitting asks once while changes are not saved.
    key(&mut app, KeyCode::Char('q'));
    assert!(!app.quit);
    assert!(screen(&mut app).contains("press q again"));
    // With the Russian layout «й» is q.
    key(&mut app, KeyCode::Char('й'));
    assert!(app.quit);

    // Undo brings back what is saved.
    let mut app = env.app(&root);
    key(&mut app, KeyCode::Char('2'));
    click(&mut app, "[ ] broken");
    click(&mut app, " Undo changes ");
    assert!(screen(&mut app).contains("[ ] broken"));
    key(&mut app, KeyCode::Char('q'));
    assert!(app.quit);
}

fn codex_models() -> Vec<(AgentKind, Result<ModelList, String>)> {
    vec![
        (
            AgentKind::Codex,
            Ok(ModelList {
                agent: AgentKind::Codex,
                fetched: 1,
                models: vec![
                    model("gpt-6.1-sol", &["low", "medium", "high"], Some("low"), true),
                    model("gpt-5.5", &["medium", "xhigh"], Some("medium"), false),
                ],
            }),
        ),
        (
            AgentKind::Antigravity,
            Err("agy did not answer in 90 s".into()),
        ),
    ]
}

#[test]
fn models_and_levels_come_from_the_agents_lists() {
    let env = Env::new();
    let root = env.path("test");
    project(&root);
    let mut app = env.app(&root);
    app.asker = |_| codex_models();
    click(&mut app, "2 Roles");
    click(&mut app, " Refresh models ");
    for _ in 0..100 {
        app.tick();
        if app.asking.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let text = screen(&mut app);
    assert!(text.contains("Models updated: codex 2"), "{text}");
    assert!(text.contains("antigravity: agy did not answer"), "{text}");
    assert!(env.home.path().join("models/codex.json").is_file());

    // Moving to codex takes its default model at its default level.
    click(&mut app, "developer  claude");
    click(&mut app, "( ) codex ");
    let text = screen(&mut app);
    assert!(text.contains("(•) gpt-6.1-sol"), "{text}");
    assert!(text.contains("(agent's default)"), "{text}");
    assert!(text.contains("[low]"), "{text}");
    // Another model keeps a level it takes, otherwise gets its own default.
    click(&mut app, "( ) gpt-5.5");
    assert!(screen(&mut app).contains("[medium]"));
    // A click on the level moves to the next one, then back to the default.
    click(&mut app, "Effort");
    assert!(screen(&mut app).contains("[xhigh]"));
    click(&mut app, "Effort");
    assert!(screen(&mut app).contains("[agent's default]"));
    click(&mut app, "Effort");
    click(&mut app, " Save ");
    let developer = &config(&root).roles[&Role::Developer];
    assert_eq!(developer.model.as_deref(), Some("gpt-5.5"));
    assert_eq!(developer.effort.as_deref(), Some("medium"));

    // The tester on codex too: it gets the developer's choice.
    click(&mut app, "tester     claude");
    click(&mut app, "( ) codex ");
    assert!(screen(&mut app).contains("(•) gpt-5.5"));
    // Back to claude, which has no list: the agent's default, no level.
    click(&mut app, "( ) claude ");
    let text = screen(&mut app);
    assert!(text.contains("(•) agent's default"), "{text}");
    assert!(!text.contains("Effort"), "{text}");
}

#[test]
fn security_on_the_developers_agent_and_model_is_warned_about() {
    let env = Env::new();
    let root = env.path("test");
    project(&root);
    let mut app = env.app(&root);
    click(&mut app, "2 Roles");
    let warning = "Developer and Security use the same agent and model";

    // A new project gives every role Claude with its default model.
    click(&mut app, "architect  claude");
    let architect = screen(&mut app);
    click(&mut app, "security   claude");
    let same = screen(&mut app);
    click(&mut app, "( ) codex ");
    let other = screen(&mut app);

    assert!(!architect.contains(warning), "{architect}");
    assert!(same.contains(warning), "{same}");
    assert!(same.contains("less independent"), "{same}");
    assert!(!other.contains(warning), "{other}");
}

#[test]
fn a_tester_on_the_developers_agent_and_model_is_warned_about() {
    let env = Env::new();
    let root = env.path("test");
    project(&root);
    let mut app = env.app(&root);
    click(&mut app, "2 Roles");
    let warning = "Developer and Tester use the same agent and model";

    click(&mut app, "tester     claude");
    let same = screen(&mut app);
    click(&mut app, "( ) codex ");
    let other = screen(&mut app);

    assert!(same.contains(warning), "{same}");
    assert!(!other.contains(warning), "{other}");
}

#[test]
fn a_role_with_commands_and_an_outside_server_is_warned_about() {
    let env = Env::new();
    let root = env.path("test");
    project(&root);
    let file = root.join(".harness/harness.toml");
    let text = fs::read_to_string(&file).unwrap().replace(
        "[roles.developer]\nagent = \"claude\"\n",
        "[roles.developer]\nagent = \"claude\"\nmcp = [\"web\"]\n",
    ) + "\n[mcp.web]\nurl = \"https://example.com/mcp\"\n";
    fs::write(&file, text).unwrap();
    let mut app = env.app(&root);
    click(&mut app, "2 Roles");
    let warning = "runs commands and reads from outside through: web";

    click(&mut app, "developer  claude");
    let developer = screen(&mut app);
    click(&mut app, "tester     claude");
    let tester = screen(&mut app);

    assert!(developer.contains(warning), "{developer}");
    assert!(!tester.contains(warning), "{tester}");
}
