//! Tests of the Agents tab: the catalog, install, update, remove and sign in.

use super::*;

/// Codex is installed but old, Claude is installed and new, nothing else.
fn fake_agents(credentials: Option<&Path>) -> Vec<harness_agents::install::catalog::Status> {
    use harness_agents::install::catalog;
    // Codex sits in the user's own npm folder, so the tab may update it.
    let local = harness_platform::home::home_dir().map_or_else(
        || PathBuf::from("/bin/codex"),
        |home| home.join(".local/bin/codex"),
    );
    let find = move |name: &str| match name {
        "claude" => Some(PathBuf::from("/bin/claude")),
        "codex" => Some(local.clone()),
        "dsh" => Some(PathBuf::from("/bin/dsh")),
        _ => None,
    };
    let version = |path: &Path| {
        Ok(if path.ends_with("codex") {
            "codex-cli 0.150.0".to_string()
        } else if path.ends_with("dsh") {
            "0.2.0-rc.2".to_string()
        } else {
            "2.1.300 (Claude Code)".to_string()
        })
    };
    catalog::check_with(catalog::CATALOG, &find, &version, credentials)
}

#[test]
fn the_agents_tab_shows_the_catalog_with_what_is_installed() {
    let env = Env::new();
    // Works without an open project.
    let mut app = env.app(env.code.path());
    app.agent_checker = fake_agents;
    key(&mut app, KeyCode::Char('8'));
    assert_eq!(app.tab, Tab::Agents);
    assert!(app.agents.checking);
    for _ in 0..100 {
        app.tick();
        if app.agents.known {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(app.agents.known && !app.agents.checking);
    for _ in 0..100 {
        app.tick();
        if !app.agents.tools.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let text = screen_of_width(&mut app, 160);
    // Under the list: the other programs, and how to get what is missing.
    let installer = harness_platform::program::installer_command();
    for part in [
        "Computer",
        "✓ Git 2.43.0",
        "! Node.js 20.11.1 · older than 22.19",
        "✗ npx not found",
        "Choose a program above",
        // The whole command fits in the panel (it wraps at its spaces).
        installer.split(' ').next().unwrap(),
        installer.split(' ').next_back().unwrap(),
    ] {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }
    for part in [
        "8 Agents",
        "✓ Claude Code",
        "! Codex CLI",
        "○ Antigravity CLI",
        "○ GitHub Copilot CLI  · not implemented",
        // DeepSeek Harness, and NVIDIA's models inside it, count both.
        "Agents installed: 4 of",
        "✓ DeepSeek Harness + NVIDIA",
        "○ Claude Code + GLM",
        "✓ Installed: /bin/claude · version 2.1.300",
        "No login: press «Sign in».",
        "Update with the maker's command:",
        "claude update",
    ] {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }

    // An old Codex says so, and offers its update.
    key(&mut app, KeyCode::Down);
    let text = screen_of_width(&mut app, 160);
    assert!(text.contains("! Older than 0.158.0"), "{text}");
    assert!(text.contains("@openai/codex@latest"), "{text}");

    // Not installed: the install command for this system.
    app.agents.select(2);
    let text = screen_of_width(&mut app, 160);
    assert!(text.contains("○ Not installed"), "{text}");
    assert!(text.contains("Install with the maker's command:"), "{text}");

    // «Check again» asks once more; a click on the list selects.
    click(&mut app, "Check again");
    assert!(app.agents.checking);
    click(&mut app, "Antigravity CLI");
    assert_eq!(app.agents.current().unwrap().entry.id, "antigravity");
}

/// Prints two lines and succeeds.
fn fake_installer(command: &str, tx: &mpsc::Sender<JobEvent>) {
    let _ = tx.send(JobEvent::Line(format!("running {command}")));
    let _ = tx.send(JobEvent::Line("added 1 package".into()));
    let _ = tx.send(JobEvent::Done(Ok(())));
}

/// Opens the Agents tab with the fake agents and waits for the check.
fn agents_app(env: &Env) -> App {
    let mut app = env.app(env.code.path());
    app.agent_checker = fake_agents;
    app.installer = fake_installer;
    key(&mut app, KeyCode::Char('8'));
    wait_for_agents(&mut app);
    app
}

/// Waits for the check of the agents and of the other programs: they run in
/// two threads, and a busy machine can finish the agents first.
fn wait_for_agents(app: &mut App) {
    for _ in 0..200 {
        app.tick();
        if !app.agents.checking && app.tool_check.is_none() && app.install_events.is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the agents were not checked");
}

#[test]
fn a_missing_program_is_installed_in_the_terminal_after_confirming() {
    use harness_agents::install::tools::Tool;
    let env = Env::new();
    let mut app = agents_app(&env);
    let agents = app.agents.statuses.len();

    // A click on npx in the «Computer» panel shows what it is and how to get it.
    click(&mut app, "✗ npx");
    assert_eq!(app.agents.tool, Some(2));
    let command = Tool::Npx.install_command().unwrap();
    let text = screen_of_width(&mut app, 200);
    for part in [
        "About the program",
        "✗ Not found on this computer",
        "Starts most MCP servers",
        "runs this command in this window",
        "https://nodejs.org/en/download",
    ] {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }
    // Remove and Sign in are about agents only.
    assert!(app.agents.next_step(true).is_none());
    assert!(app.agents.sign_in_target().is_none());

    // «Install» asks first, then hands the command to the terminal.
    key(&mut app, KeyCode::Char('i'));
    let (_, form) = app.form.as_ref().unwrap();
    assert!(form.text.contains(&command), "{}", form.text);
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.tool_install.take(), Some(("npx", command)));
    assert!(app.agents.job.is_none());

    // Back from the terminal: the computer is checked again.
    app.finish_tool_install("npx", Err("exit status: 1".into()));
    assert_eq!(
        app.message.as_ref().unwrap().text,
        "npx: the command failed (exit status: 1)"
    );
    assert!(app.agents.checking);
    wait_for_agents(&mut app);

    // Git is there: nothing to install for it.
    app.agents.select_tool(0);
    assert!(app.agents.tool_step().is_none());
    // The keys go from the last agent down into the programs, and back.
    app.agents.select(agents - 1);
    key(&mut app, KeyCode::Down);
    assert_eq!(app.agents.tool, Some(0));
    key(&mut app, KeyCode::Up);
    assert_eq!((app.agents.tool, app.agents.selected), (None, agents - 1));
    // A click on an agent chooses the agent again.
    app.agents.select_tool(1);
    click(&mut app, "Claude Code");
    assert_eq!(app.agents.tool, None);
}

#[test]
fn a_github_cli_without_a_login_is_signed_in_in_the_terminal() {
    use harness_agents::install::tools::{Tool, ToolStatus};
    let env = Env::new();
    let mut app = agents_app(&env);
    let mut tools = app.agents.tools.clone();
    tools.push(ToolStatus {
        tool: Tool::GitHubCli,
        path: Some(PathBuf::from("/bin/gh")),
        version: Some("2.62.0".to_string()),
        signed_in: Some(false),
    });
    app.agents.tools_checked(tools);

    click(&mut app, "! GitHub CLI 2.62.0 · not signed in");
    let text = screen_of_width(&mut app, 200);
    for part in [
        "! Not signed in to GitHub",
        "the harness never sees the token",
        "https://cli.github.com",
    ] {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }
    // It is installed: «Install» does nothing, «Sign in» takes the terminal.
    key(&mut app, KeyCode::Char('i'));
    assert!(app.form.is_none());
    key(&mut app, KeyCode::Char('l'));
    assert_eq!(
        app.tool_sign_in.take(),
        Some(("GitHub CLI", PathBuf::from("/bin/gh")))
    );
    assert_eq!(app.sign_in, None);

    // Back from the terminal: the computer is checked again for the login.
    app.finish_tool_sign_in("GitHub CLI", Ok(()));
    assert_eq!(
        app.message.as_ref().unwrap().text,
        "GitHub CLI: signed in, the computer is checked again"
    );
    assert!(app.agents.checking);
    wait_for_agents(&mut app);
    // A program without a login has no «Sign in».
    app.agents.select_tool(0);
    assert!(app.agents.tool_sign_in().is_none());
}

#[test]
fn an_agent_is_updated_after_its_command_is_confirmed() {
    let env = Env::new();
    let mut app = agents_app(&env);
    // Codex is installed but old: «Update» shows the command first.
    app.agents.select(1);
    let text = screen_of_width(&mut app, 160);
    assert!(text.contains(" Update "), "{text}");
    key(&mut app, KeyCode::Char('i'));
    let text = screen_of_width(&mut app, 160);
    assert!(text.contains("Update Codex CLI?"), "{text}");
    assert!(text.contains("@openai/codex@latest"), "{text}");
    // Escape changes its mind: nothing runs.
    key(&mut app, KeyCode::Esc);
    assert!(app.agents.job.is_none());

    key(&mut app, KeyCode::Char('i'));
    key(&mut app, KeyCode::Enter);
    assert!(app.agents.job.as_ref().unwrap().running());
    wait_for_agents(&mut app);
    let job = app.agents.job.as_ref().unwrap();
    assert_eq!(job.done, Some(Ok(())));
    assert_eq!(job.lines.len(), 2);
    let text = screen_of_width(&mut app, 160);
    for part in ["Codex CLI updated", "added 1 package", "$ npm install -g"] {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }
    // Afterwards the computer was checked again.
    assert!(app.agents.known && !app.agents.checking);
}

#[test]
fn a_codex_in_a_system_folder_shows_the_terminal_commands() {
    fn system_codex(credentials: Option<&Path>) -> Vec<harness_agents::install::catalog::Status> {
        use harness_agents::install::catalog;
        let find = |name: &str| (name == "codex").then(|| PathBuf::from("/usr/bin/codex"));
        let version = |_: &Path| Ok("codex-cli 0.150.0".to_string());
        catalog::check_with(catalog::CATALOG, &find, &version, credentials)
    }
    if harness_platform::program::npm_user_prefix().is_none() {
        // Only Linux keeps npm's global folder out of the user's reach.
        return;
    }
    let env = Env::new();
    let mut app = env.app(env.code.path());
    app.agent_checker = system_codex;
    key(&mut app, KeyCode::Char('8'));
    wait_for_agents(&mut app);
    app.agents.select(1);
    assert!(app.agents.next_step(false).is_none());
    assert!(app.agents.next_step(true).is_none());
    let text = screen_of_width(&mut app, 200);
    for part in [
        "in a terminal",
        "sudo npm install -g @openai/codex@latest",
        "sudo npm uninstall -g @openai/codex",
    ] {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }
}

#[test]
fn claude_alone_does_not_mark_glm_installed() {
    let env = Env::new();
    let mut app = agents_app(&env);
    let glm = app
        .agents
        .statuses
        .iter()
        .position(|s| s.entry.id == "claude+glm")
        .unwrap();
    app.agents.select(glm);
    let text = screen_of_width(&mut app, 160);
    assert!(text.contains("○ Claude Code + GLM"), "{text}");
    assert!(
        text.contains("Claude Code is installed, but the harness"),
        "{text}"
    );
    // Nothing to install or update for it yet.
    assert!(app.agents.next_step(false).is_none() && app.agents.next_step(true).is_none());
    // A missing agent without the maker's command for this system has none either.
    let kiro = app
        .agents
        .statuses
        .iter()
        .position(|s| s.entry.id == "kiro")
        .unwrap();
    app.agents.select(kiro);
    assert!(app.agents.next_step(false).is_none() && app.agents.next_step(true).is_none());
    let text = screen_of_width(&mut app, 160);
    assert!(
        text.contains("How to install: see https://kiro.dev"),
        "{text}"
    );
}

#[test]
fn an_installed_agent_is_removed_after_confirming() {
    let env = Env::new();
    let mut app = agents_app(&env);
    // Claude Code is installed: «Remove» deletes its program file.
    app.agents.select(0);
    let text = screen_of_width(&mut app, 160);
    assert!(text.contains(" Remove "), "{text}");
    key(&mut app, KeyCode::Delete);
    let text = screen_of_width(&mut app, 160);
    assert!(text.contains("Remove Claude Code?"), "{text}");
    assert!(text.contains("saved logins stay"), "{text}");
    let (_, form) = app.form.as_ref().unwrap();
    assert!(form.text.contains("/bin/claude"), "{}", form.text);
    assert!(form.text.contains("Remote Control"), "{}", form.text);
    key(&mut app, KeyCode::Enter);
    wait_for_agents(&mut app);
    assert_eq!(app.agents.job.as_ref().unwrap().done, Some(Ok(())));
    assert!(screen_of_width(&mut app, 160).contains("Claude Code removed"));

    // Nothing to remove for an agent that is not installed.
    app.agents.select(2);
    assert!(app.agents.next_step(true).is_none());
}

#[test]
fn sign_in_is_offered_for_installed_agents_the_harness_runs() {
    let env = Env::new();
    let mut app = agents_app(&env);
    // Claude Code is installed: «Sign in» gives the terminal to `harness login claude`.
    app.agents.select(0);
    let text = screen_of_width(&mut app, 160);
    assert!(text.contains(" Sign in "), "{text}");
    assert!(text.contains("No login: press «Sign in»."), "{text}");
    key(&mut app, KeyCode::Char('l'));
    assert_eq!(app.sign_in.take(), Some(("claude", "Claude Code")));
    // DeepSeek Harness signs in with the DeepSeek key.
    let deepseek = app
        .agents
        .statuses
        .iter()
        .position(|s| s.entry.id == "dsh")
        .unwrap();
    app.agents.select(deepseek);
    key(&mut app, KeyCode::Char('l'));
    assert_eq!(app.sign_in.take().map(|(login, _)| login), Some("deepseek"));
    // NVIDIA's models in it sign in with the NVIDIA key.
    let nvidia = app
        .agents
        .statuses
        .iter()
        .position(|s| s.entry.id == "dsh+nvidia")
        .unwrap();
    app.agents.select(nvidia);
    key(&mut app, KeyCode::Char('l'));
    assert_eq!(app.sign_in.take().map(|(login, _)| login), Some("nvidia"));
    // Not installed, or only in the catalog: nothing to sign in to.
    for id in ["antigravity", "copilot"] {
        let index = app
            .agents
            .statuses
            .iter()
            .position(|s| s.entry.id == id)
            .unwrap();
        app.agents.select(index);
        key(&mut app, KeyCode::Char('l'));
        assert_eq!(app.sign_in, None, "{id}");
    }
}

#[test]
fn roles_offer_only_agents_ready_on_the_agents_tab() {
    let env = Env::new();
    let root = env.path("test");
    project(&root);
    let mut app = env.app(&root);
    app.agent_checker = fake_agents;
    key(&mut app, KeyCode::Char('8'));
    wait_for_agents(&mut app);
    click(&mut app, "2 Roles");
    let text = screen_of_width(&mut app, 160);
    // Claude is installed without a login: it stays, as the roles use it, but
    // marked; Codex is installed without a login, Antigravity not at all.
    assert!(text.contains("(•) claude"), "{text}");
    assert!(text.contains("not ready"), "{text}");
    for gone in ["( ) codex ", "( ) dsh", "( ) antigravity"] {
        assert!(!text.contains(gone), "{gone:?} in:\n{text}");
    }

    // Signing in to Claude and Codex makes them ready.
    let credentials = env.home.path().join("credentials");
    harness_agents::install::credentials::save_token(
        &credentials,
        "claude",
        &harness_agents::install::credentials::Secret::new("t"),
    )
    .unwrap();
    fs::create_dir_all(credentials.join("codex")).unwrap();
    fs::write(credentials.join("codex/auth.json"), "{}").unwrap();
    app.finish_sign_in("Claude Code", Ok(()));
    assert_eq!(
        app.message.as_ref().unwrap().text,
        "Claude Code: login saved"
    );
    let text = screen_of_width(&mut app, 160);
    assert!(text.contains("( ) codex "), "{text}");
    assert!(!text.contains("not ready"), "{text}");
    assert!(!text.contains("( ) antigravity"), "{text}");
}

#[test]
fn an_agent_without_an_adapter_says_loudly_it_is_not_implemented() {
    let env = Env::new();
    let mut app = agents_app(&env);
    let copilot = app
        .agents
        .statuses
        .iter()
        .position(|s| s.entry.id == "copilot")
        .unwrap();
    app.agents.select(copilot);
    let text = screen_of_width(&mut app, 160);
    for part in [
        "⚠ NOT IMPLEMENTED YET",
        "it has no adapter",
        "ask the developer and it will be implemented",
    ] {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }
    // Installing it is allowed, but the confirm window says it first.
    key(&mut app, KeyCode::Char('i'));
    let (_, form) = app.form.as_ref().unwrap();
    assert!(
        form.text
            .starts_with("Note: the harness cannot work with this agent yet"),
        "{}",
        form.text
    );
    key(&mut app, KeyCode::Esc);

    // In Russian too.
    key(&mut app, KeyCode::Char('L'));
    let text = screen_of_width(&mut app, 160);
    for part in [
        "⚠ ПОКА НЕ РЕАЛИЗОВАНО",
        "· не реализовано",
        "обратитесь к программисту",
    ] {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }
    // An agent the harness runs has none of it.
    app.agents.select(0);
    assert!(!screen_of_width(&mut app, 160).contains("ПОКА НЕ РЕАЛИЗОВАНО"));
}

#[test]
fn any_acp_agent_says_how_to_connect_it_and_offers_nothing_to_run() {
    let env = Env::new();
    let mut app = agents_app(&env);
    let acp = app
        .agents
        .statuses
        .iter()
        .position(|s| s.entry.is_any_acp())
        .unwrap();
    app.agents.select(acp);
    let text = screen_of_width(&mut app, 160);
    for part in [
        "· Any ACP agent",
        "Roles tab: pick a role, choose the agent «acp»",
        "`opencode acp`",
        "agentclientprotocol.com",
    ] {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }
    // It is no program: nothing to install, remove or sign in to.
    for part in ["Not installed", "No login", "NOT IMPLEMENTED"] {
        assert!(!text.contains(part), "{part:?} in:\n{text}");
    }
    assert!(app.agents.next_step(false).is_none());
    assert!(app.agents.next_step(true).is_none());
    assert!(app.agents.sign_in_target().is_none());

    key(&mut app, KeyCode::Char('L'));
    let text = screen_of_width(&mut app, 160);
    assert!(text.contains("Вкладка «Роли»"), "{text}");
}

/// Says that release 9.9.9 is out.
#[expect(
    clippy::unnecessary_wraps,
    reason = "a fake must match the `ReleaseChecker` function type"
)]
fn newer_release() -> Result<Option<String>, String> {
    Ok(Some("9.9.9".into()))
}

/// The Agents tab, with the harness checked against `checker`.
fn release_app(env: &Env, from_source: bool) -> App {
    let mut app = env.app(env.code.path());
    app.agent_checker = fake_agents;
    app.release_checker = newer_release;
    app.updater = |tx| {
        let _ = tx.send(JobEvent::Line("Downloading 9.9.9".into()));
        let _ = tx.send(JobEvent::Done(Ok(())));
    };
    app.agents.release.from_source = from_source;
    // A release build: the tests themselves are built from a git folder.
    app.agents.release.source_folder = None;
    key(&mut app, KeyCode::Char('8'));
    wait_for_agents(&mut app);
    for _ in 0..200 {
        app.tick();
        if app.release_check.is_none() {
            return app;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the release was not checked");
}

#[test]
fn a_newer_harness_is_offered_in_the_top_bar_and_installed_after_confirming() {
    use harness_agents::install::update::VERSION;
    let env = Env::new();
    let mut app = release_app(&env, false);
    key(&mut app, KeyCode::Char('7'));
    let text = screen(&mut app);
    assert!(text.contains("↑ Update to 9.9.9"), "{text}");
    assert!(!text.contains(&format!("v{VERSION}")), "{text}");

    // The button in the top bar opens the Agents tab and asks first.
    click(&mut app, "↑ Update to 9.9.9");
    assert_eq!(app.tab, Tab::Agents);
    let (_, form) = app.form.as_ref().unwrap();
    assert!(
        form.title.contains("Update AI Harness to 9.9.9?"),
        "{}",
        form.title
    );
    assert!(form.text.contains("SHA256SUMS.txt"), "{}", form.text);
    key(&mut app, KeyCode::Enter);
    assert!(app.agents.job.as_ref().unwrap().running());
    wait_for_agents(&mut app);

    let (message, problem) = shown(&app);
    assert!(!problem);
    assert!(
        message.contains("AI Harness 9.9.9 is installed"),
        "{message}"
    );
    let text = screen_of_width(&mut app, 160);
    let installed = format!("AI Harness {VERSION} · 9.9.9 installed: close the harness");
    for part in [installed.as_str(), "Downloading 9.9.9", "$ harness update"] {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }
    // Installed once: not offered again until the harness is opened anew.
    assert!(!text.contains("↑ Update to"), "{text}");
    key(&mut app, KeyCode::Char('u'));
    assert!(app.form.is_none());
}

#[test]
fn the_agents_tab_says_when_a_newer_harness_is_out() {
    use harness_agents::install::update::VERSION;
    let env = Env::new();
    let mut app = release_app(&env, false);
    let text = screen_of_width(&mut app, 160);
    let line = format!("! AI Harness {VERSION} · 9.9.9 is out: «Update Harness» (u)");
    assert!(text.contains(&line), "{text}");
    // The key does what the button does.
    key(&mut app, KeyCode::Char('u'));
    let (_, form) = app.form.as_ref().unwrap();
    assert!(form.title.contains("9.9.9"), "{}", form.title);
}

#[test]
fn a_harness_built_from_source_shows_its_version_but_no_update() {
    use harness_agents::install::update::VERSION;
    let env = Env::new();
    let mut app = release_app(&env, true);
    let text = screen_of_width(&mut app, 160);
    assert!(text.contains(&format!("v{VERSION}")), "{text}");
    assert!(text.contains("built from the source code"), "{text}");
    assert!(!text.contains("↑ Update to"), "{text}");
    key(&mut app, KeyCode::Char('u'));
    assert!(app.form.is_none());
}

#[test]
fn a_harness_built_from_its_git_folder_is_pulled_and_built() {
    let env = Env::new();
    let mut app = release_app(&env, false);
    app.agents.release.source_folder = Some(env.code.path().to_path_buf());

    key(&mut app, KeyCode::Char('u'));

    let (_, form) = app.form.as_ref().unwrap();
    assert!(form.text.contains("git pull --ff-only"), "{}", form.text);
    assert!(form.text.contains("cargo install"), "{}", form.text);
    let folder = env.code.path().display().to_string();
    assert!(form.text.contains(&folder), "{}", form.text);
}

/// The Agents tab with a fake drill: `failed` makes one brake fail.
fn drill_app(env: &Env, failed: bool) -> App {
    let mut app = env.app(env.code.path());
    app.agent_checker = fake_agents;
    app.driller = if failed {
        |tx| {
            let _ = tx.send(JobEvent::Line("✗ the agent plants a git hook: left".into()));
            let _ = tx.send(JobEvent::Done(Err("1 of 8 brakes did not work".into())));
        }
    } else {
        |tx| {
            let _ = tx.send(JobEvent::Line("✓ the agent makes a git commit".into()));
            let _ = tx.send(JobEvent::Done(Ok(())));
        }
    };
    key(&mut app, KeyCode::Char('8'));
    wait_for_agents(&mut app);
    app
}

#[test]
fn the_fire_drill_button_shows_each_brake_and_the_end() {
    // Arrange
    let env = Env::new();
    let mut app = drill_app(&env, false);

    // Act: the button, clicked.
    click(&mut app, "Fire drill");
    assert_eq!(
        app.agents.job.as_ref().unwrap().kind,
        crate::tabs::agents::JobKind::Drill
    );
    wait_for_agents(&mut app);

    // Assert
    let (message, problem) = shown(&app);
    assert!(!problem);
    assert_eq!(message, "Fire drill: every brake works");
    let text = screen_of_width(&mut app, 160);
    for part in ["$ harness drill", "✓ the agent makes a git commit"] {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }
}

#[test]
fn a_failed_brake_of_the_drill_is_shown_as_a_problem() {
    let env = Env::new();
    let mut app = drill_app(&env, true);

    // The key does what the button does.
    key(&mut app, KeyCode::Char('d'));
    wait_for_agents(&mut app);

    let (message, problem) = shown(&app);
    assert!(problem);
    assert!(message.contains("a brake did not work"), "{message}");
    let text = screen_of_width(&mut app, 160);
    for part in [
        "✗ the agent plants a git hook",
        "1 of 8 brakes did not work",
    ] {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }
}
