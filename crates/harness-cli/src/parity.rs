//! Lisa's rule: every `harness` command can also be done in the TUI, and the
//! table below says how. It also says which MCP tool does the same for an
//! agent, or why there is none. A new command without a row fails the test,
//! so nobody has to remember the rule.

use clap::CommandFactory;

use crate::cli::Cli;

/// Where a command lives in the TUI.
#[derive(Debug, Clone, Copy)]
enum Tui {
    /// A button or key whose label is this translation key (`section.key`
    /// in `crates/harness-tui/locales/*.toml`).
    Button(&'static str),
    /// Needs no button, for the reason given.
    NotNeeded(&'static str),
}

/// What an agent driving the harness through MCP (`harness mcp-serve`) has.
#[derive(Debug, Clone, Copy)]
enum Mcp {
    /// The tool with this name.
    Tool(&'static str),
    /// Only the user may do it, for the reason given.
    UserOnly(&'static str),
}

/// Every command, as it is typed after `harness`, with its TUI and MCP way.
const COMMANDS: &[(&str, Tui, Mcp)] = &[
    (
        "init",
        Tui::Button("form.init_title"),
        Mcp::Tool("init_project"),
    ),
    (
        "github",
        Tui::Button("projects.connect_github"),
        Mcp::Tool("connect_github"),
    ),
    (
        "login",
        Tui::Button("agents.run_sign_in"),
        Mcp::UserOnly("a login is a secret, and secrets never pass through an agent"),
    ),
    (
        "secret set",
        Tui::Button("mcp.set_secret"),
        Mcp::UserOnly("secrets never pass through an agent"),
    ),
    (
        "secret list",
        Tui::Button("mcp.secret_saved"),
        Mcp::Tool("list_secrets"),
    ),
    (
        "mcp login",
        Tui::Button("mcp.sign_in"),
        Mcp::UserOnly("the user signs in in the browser"),
    ),
    (
        "mcp logout",
        Tui::Button("mcp.sign_out"),
        Mcp::UserOnly("the user signs in and out"),
    ),
    (
        "marketplace add",
        Tui::Button("plugins.add_catalog"),
        Mcp::Tool("add_catalog"),
    ),
    (
        "marketplace list",
        Tui::Button("plugins.catalogs"),
        Mcp::Tool("list_catalogs"),
    ),
    (
        "marketplace update",
        Tui::Button("plugins.update_catalog"),
        Mcp::Tool("update_catalog"),
    ),
    (
        "marketplace remove",
        Tui::Button("plugins.remove_catalog"),
        Mcp::Tool("remove_catalog"),
    ),
    (
        "plugin list",
        Tui::Button("plugins.catalog_title"),
        Mcp::Tool("list_plugins"),
    ),
    (
        "plugin add",
        Tui::Button("plugins.add"),
        Mcp::UserOnly("a plugin brings hooks and servers that run by themselves"),
    ),
    (
        "plugin update",
        Tui::Button("plugins.update"),
        Mcp::UserOnly("a plugin brings hooks and servers that run by themselves"),
    ),
    (
        "plugin remove",
        Tui::Button("plugins.remove"),
        Mcp::Tool("remove_plugin"),
    ),
    (
        "task new",
        Tui::Button("tasks.choice_new"),
        Mcp::Tool("create_task"),
    ),
    ("run", Tui::Button("tasks.send"), Mcp::Tool("start_run")),
    ("approve", Tui::Button("tasks.send"), Mcp::Tool("decide")),
    ("reject", Tui::Button("tasks.send"), Mcp::Tool("decide")),
    (
        "note",
        Tui::Button("tasks.input_hint_note"),
        Mcp::Tool("note_for_role"),
    ),
    (
        "rethink",
        Tui::Button("tasks.choice_rethink"),
        Mcp::Tool("rethink"),
    ),
    ("stop", Tui::Button("tasks.stop_now"), Mcp::Tool("stop_run")),
    (
        "status",
        Tui::Button("tasks.header"),
        Mcp::Tool("task_status"),
    ),
    (
        "triage",
        Tui::Button("tasks.triage"),
        Mcp::UserOnly("it starts an agent in the user's own terminal"),
    ),
    (
        "retro",
        Tui::Button("retro.generate"),
        Mcp::Tool("retro_stats"),
    ),
    (
        "retro show",
        Tui::Button("retro.open"),
        Mcp::Tool("read_retro"),
    ),
    (
        "retro apply",
        Tui::Button("retro.apply"),
        Mcp::UserOnly("it changes the roles' skills and settings"),
    ),
    (
        "eval plan",
        Tui::Button("retro.eval"),
        Mcp::Tool("eval_plan"),
    ),
    (
        "eval run",
        Tui::Button("retro.eval_run"),
        Mcp::Tool("eval_run"),
    ),
    (
        "eval show",
        Tui::Button("retro.eval_results"),
        Mcp::Tool("eval_show"),
    ),
    (
        "allow-command",
        Tui::Button("retro.allow"),
        Mcp::UserOnly("it widens what a role may run"),
    ),
    (
        "tui",
        Tui::NotNeeded("it opens the TUI itself"),
        Mcp::UserOnly("a window for the user"),
    ),
    (
        "models",
        Tui::Button("roles.refresh"),
        Mcp::Tool("list_models"),
    ),
    (
        "agents",
        Tui::Button("tabs.agents"),
        Mcp::Tool("list_agents"),
    ),
    ("doctor", Tui::Button("agents.check"), Mcp::Tool("doctor")),
    ("drill", Tui::Button("agents.run_drill"), Mcp::Tool("drill")),
    (
        "drill-agent",
        Tui::NotNeeded("only `harness drill` starts it"),
        Mcp::UserOnly("only `harness drill` starts it"),
    ),
    (
        "update",
        Tui::Button("agents.run_update_harness"),
        Mcp::UserOnly("it replaces the program the MCP server runs from"),
    ),
    (
        "mcp-serve",
        Tui::NotNeeded("it is how an agent reaches the harness"),
        Mcp::UserOnly("it is the MCP server itself"),
    ),
    (
        "mcp-exec",
        Tui::NotNeeded("only Codex starts it"),
        Mcp::UserOnly("only Codex starts it"),
    ),
    (
        "mcp-remote",
        Tui::NotNeeded("only the agents start it"),
        Mcp::UserOnly("only the agents start it"),
    ),
];

/// Every command `clap` knows, as typed after `harness` (`plugin add`). A
/// group like `plugin` counts only when it also works without a subcommand,
/// as `harness retro <task>` does.
fn commands(command: &clap::Command, prefix: &str, found: &mut Vec<String>) {
    for sub in command.get_subcommands() {
        let name = format!("{prefix}{}", sub.get_name());
        if !sub.has_subcommands() || !sub.is_subcommand_required_set() {
            found.push(name.clone());
        }
        commands(sub, &format!("{name} "), found);
    }
}

/// The keys of a translation file, as `section.key`. A plain line reader:
/// the files hold only `[section]` headers and `key = "text"` lines.
fn translation_keys(code: &str) -> Vec<String> {
    let path = format!(
        "{}/../harness-tui/locales/{code}.toml",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(path).unwrap();
    let mut section = String::new();
    let mut keys = Vec::new();
    for line in text.lines() {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.to_string();
        } else if let Some((key, _)) = line.split_once(" = ") {
            if !key.starts_with('#') && !key.starts_with(' ') {
                keys.push(format!("{section}.{key}"));
            }
        }
    }
    keys
}

#[test]
fn every_command_has_a_row_in_the_table() {
    let mut known = Vec::new();
    commands(&Cli::command(), "", &mut known);
    let in_table: Vec<&str> = COMMANDS.iter().map(|(name, _, _)| *name).collect();

    let without_row: Vec<&String> = known
        .iter()
        .filter(|name| !in_table.contains(&name.as_str()))
        .collect();
    let without_command: Vec<&&str> = in_table
        .iter()
        .filter(|name| !known.iter().any(|k| k == *name))
        .collect();
    assert!(
        without_row.is_empty(),
        "add these commands to COMMANDS with their TUI button and MCP tool \
         (Lisa's rule: no command only on the command line): {without_row:?}"
    );
    assert!(
        without_command.is_empty(),
        "COMMANDS names commands that do not exist: {without_command:?}"
    );
}

#[test]
fn every_tui_button_has_its_text_in_both_languages() {
    for code in ["en", "ru"] {
        let keys = translation_keys(code);
        for (name, tui, _) in COMMANDS {
            if let Tui::Button(key) = tui {
                assert!(
                    keys.iter().any(|k| k == key),
                    "{name}: the TUI button {key} is not in {code}.toml"
                );
            }
        }
    }
}

#[test]
fn every_mcp_tool_exists() {
    let tools = harness_agents::mcp::serve::tool_names();
    for (name, _, mcp) in COMMANDS {
        if let Mcp::Tool(tool) = mcp {
            assert!(
                tools.iter().any(|t| t == tool),
                "{name}: the MCP server has no tool {tool}"
            );
        }
    }
}

#[test]
fn every_exception_says_why() {
    for (name, tui, mcp) in COMMANDS {
        if let Tui::NotNeeded(why) = tui {
            assert!(
                !why.trim().is_empty(),
                "{name}: say why it needs no TUI button"
            );
        }
        if let Mcp::UserOnly(why) = mcp {
            assert!(
                !why.trim().is_empty(),
                "{name}: say why only the user may do it"
            );
        }
    }
}

#[test]
fn the_helpers_find_what_they_look_for() {
    let keys = translation_keys("en");
    assert!(keys.contains(&"tabs.tasks".to_string()));
    assert!(!keys.iter().any(|k| k.contains('#')));
    let mut known = Vec::new();
    commands(&Cli::command(), "", &mut known);
    assert!(known.contains(&"plugin add".to_string()));
    assert!(known.contains(&"retro".to_string()));
    assert!(!known.contains(&"plugin".to_string()));
}
