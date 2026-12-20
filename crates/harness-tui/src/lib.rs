//! `harness tui`: the harness in a full-screen terminal window, with tabs.
//!
//! ```text
//!  harness-test │ 1 Tasks │ 2 Roles │ 3 Skills │ … │ 7 Projects   [ + New project ] [ EN ]
//! ┌ Tasks ─────────────┐┌ task-001 · round 2 of 5 · done ──────────────────────────┐
//! │> task-001  done    ││  r1 architect  approved → human    Design ready          │
//! ...
//!  click or 1–8 tabs · ↑↓ select · wheel scroll · … · L language · q quit
//! ```
//!
//! Everything works with the mouse (click, double click, wheel) and with the
//! keyboard. The terminal's own text selection works with Shift held down
//! (on a Mac: Option in iTerm2, fn in Terminal).
//! Every change goes through the same core functions as the CLI. The texts
//! come from translation files (see `i18n`); English is the default.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use harness_core::config::projects;
use harness_core::config::{AgentKind, McpConfig};
use harness_core::git::HARNESS_DIR;
use harness_core::mcp::registry::Entry;
use harness_core::mcp::tools::Tool;
use harness_core::mcp::McpServer;
use harness_core::models::ModelList;
use harness_core::plugins;
use harness_core::skills::SKILLS_DIR;
use harness_core::task::handoff::Role;
use ratatui::crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
};
use ratatui::crossterm::execute;

mod app;
mod tabs;
mod ui;

use crate::ui::message::Message;
use harness_agents::install::tools::ToolStatus;
use tabs::agents::{
    AgentChecker, AgentsTab, Driller, Installer, JobEvent, ReleaseChecker, ToolChecker, Updater,
};
use tabs::mcp::McpTab;
use tabs::plugins::PluginsTab;
use tabs::projects::picker::Browser;
use tabs::projects::{GitHubConnector, GitHubJob, ProjectsTab};
use tabs::retro::{RetroBuilder, RetroTab};
use tabs::roles::RolesTab;
use tabs::skills::SkillsTab;
use tabs::tasks::runner::Builder;
use tabs::tasks::TasksTab;
use ui::i18n::I18n;
use ui::{Form, Hits, Target};

/// Two clicks on the same thing within this time are a double click.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Tasks,
    Roles,
    Skills,
    Mcp,
    Plugins,
    Retro,
    Projects,
    Agents,
}

/// The tabs in order, with the key of the label.
const TABS: [(Tab, &str); 8] = [
    (Tab::Tasks, "tabs.tasks"),
    (Tab::Roles, "tabs.roles"),
    (Tab::Skills, "tabs.skills"),
    (Tab::Mcp, "tabs.mcp"),
    (Tab::Plugins, "tabs.plugins"),
    (Tab::Retro, "tabs.retro"),
    (Tab::Projects, "tabs.projects"),
    (Tab::Agents, "tabs.agents"),
];

/// The tabs of a pinned window: all but Projects, since it cannot switch.
const PINNED_TABS: [(Tab, &str); 7] = [
    (Tab::Tasks, "tabs.tasks"),
    (Tab::Roles, "tabs.roles"),
    (Tab::Skills, "tabs.skills"),
    (Tab::Mcp, "tabs.mcp"),
    (Tab::Plugins, "tabs.plugins"),
    (Tab::Retro, "tabs.retro"),
    (Tab::Agents, "tabs.agents"),
];

/// Which kind of window `harness tui` opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Window {
    /// The main window, opened from a shell: one per user, it sees every
    /// project and can switch between them.
    Main,
    /// A window pinned to one project (`harness tui --pin`), for a terminal
    /// inside Claude Code or Codex: one per project, it cannot switch.
    Pinned,
}

/// What the open form is for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Purpose {
    /// Create a project in this folder: the form asks for its name.
    NewProject(PathBuf),
    /// The folder has no harness settings yet: create them?
    InitFolder(PathBuf),
    /// Take the project off the list (the folder stays).
    Remove(PathBuf),
    /// Put the project in this folder on GitHub: the form asks for the
    /// repository's name and whether it is private.
    ConnectGitHub(PathBuf),
    /// The model of the role selected on the Roles tab.
    Model,
    /// The command of the `acp` agent (`[acp]`), from the Roles tab.
    AcpCommand,
    /// The own ACP command and variables of this role, from the Roles tab.
    AcpProfile(harness_core::task::handoff::Role),
    /// A new skill: its name and description.
    NewSkill,
    /// Delete the project's copy of a built-in skill.
    RestoreSkill(String),
    /// A new MCP server (`None`) or a change to this one.
    McpServer(Option<String>),
    /// Remove this MCP server.
    RemoveMcp(String),
    /// Save a secret for MCP servers: its name and value.
    Secret,
    /// What to search in the MCP registry.
    McpSearch,
    /// Remove this plugin from the project.
    RemovePlugin(String),
    /// Let this plugin run its hooks, its own servers; then give it to
    /// the role, if it was just added for it.
    AllowPlugin {
        name: String,
        hooks: bool,
        servers: bool,
        give: Option<Role>,
    },
    /// What to look for in the plugin catalogs.
    PluginSearch,
    /// A catalog to add: `owner/repo`, a git address or a folder.
    AddCatalog,
    /// Take this catalog off the list.
    RemoveCatalog(String),
    /// Take the new version of a plugin, after seeing what changes.
    ApplyUpdate(Box<plugins::ops::Prepared>),
    /// Make a retrospective of the open project.
    GenerateRetro,
    /// Apply these proposals of the retrospective in this folder.
    ApplyProposals(PathBuf, Vec<u32>),
    /// Let the security role run the command typed in the form.
    AllowCommand,
    /// Take the command typed in the form away from the security role.
    DisallowCommand,
    /// Plan an eval of the step typed in the form.
    PlanEval,
    /// Show the eval typed in the form.
    ShowEval,
    /// An eval's report, only to read.
    EvalReport,
    /// Run the check runs of the eval typed in the form.
    RunEval,
    /// Run this maker's command to install or update the agent named.
    RunAgentCommand {
        name: &'static str,
        action: harness_agents::install::catalog::Action,
        command: String,
    },
    /// Install the newer harness in the place of this one.
    UpdateHarness,
    /// Run this command in the terminal to install the program named.
    InstallTool { name: &'static str, command: String },
    /// Stop the running agent of the Tasks tab at once («Stop now»).
    StopNow,
}

/// What a download in the background brought.
#[derive(Debug)]
enum PluginJob {
    CatalogAdded(Result<String, String>),
    CatalogUpdated(String, Result<plugins::ops::CatalogUpdate, String>),
    Added {
        name: String,
        give: Option<Role>,
        result: Result<plugins::ops::Added, String>,
    },
    UpdateReady(String, Result<Option<plugins::ops::Prepared>, String>),
}

/// A skill file, a plugin folder or a retrospective, waiting to be opened in the editor.
#[derive(Debug, Clone, PartialEq, Eq)]
struct EditJob {
    name: String,
    path: PathBuf,
    /// The file is a fresh copy of the built-in skill: if the user changes
    /// nothing, it is deleted again.
    copied: bool,
    /// What is edited: a skill, a plugin folder, a retrospective.
    kind: EditKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Skill,
    /// The folder of the plugin `name`.
    Plugin,
    /// The text of the retrospective `name` (its number).
    Retro,
    /// A file of a task step, only looked at: without Zed, in `$EDITOR`.
    View,
}

/// What a folder is being chosen for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pick {
    NewProject,
    Open,
}

/// Opens the TUI and runs until `q`.
///
/// The main window starts with `start` if that folder is a harness project,
/// otherwise with the project opened last; a second main window is refused.
/// A pinned window opens only `start`, which must be a harness project; a
/// second pinned window on the same project is refused.
pub fn run(start: &Path, window: Window) -> Result<()> {
    app::terminal::check_size()?;
    let home = projects::harness_home();
    // Held until `run` returns. A named variable on purpose: `let _ = ...`
    // would drop the lock at once.
    let _one_window = match window {
        Window::Main => app::window_lock::hold_the_window(home.as_deref())?,
        Window::Pinned => Some(app::window_lock::hold_the_project(start)?),
    };
    // First of all: from here on, closing the window no longer kills the TUI
    // while an agent runs; the app is closed normally instead.
    let stop = app::terminal::watch_stop_signals().context("cannot listen for stop signals")?;
    // `ratatui::init` puts in a panic hook that prints when it cannot give the
    // terminal back. In a closed window that print panics again, and a panic
    // inside a panic ends the program at once, without stopping the agents.
    // So the hook from before `init` is kept, and ratatui's is replaced below.
    let hook = std::panic::take_hook();
    // The terminal is made before the app on purpose: values are dropped in
    // the opposite order, so after a panic the app (and its agents) stops
    // first, before the terminal's own clean-up, which may panic too.
    let mut terminal = ratatui::init();
    std::panic::set_hook(Box::new(move |info| {
        // Give the mouse back to the terminal even if the program panics.
        let _ = execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste);
        let _ = ratatui::try_restore();
        hook(info);
    }));
    let mut app = App::new(home, start, window);
    app.native = true;
    app.splash.open = app.splash.at_start;
    // Which agents are installed: asked once at the start, in the background.
    app.check_agents();
    // A pasted text arrives as one event, so its line breaks do not send it.
    execute!(io::stdout(), EnableMouseCapture, EnableBracketedPaste)?;
    let result = app::terminal::event_loop(&mut terminal, &mut app, &stop);
    // When the user quit, the shell comes back first and the agents stop after.
    // Otherwise the window may be gone and giving the terminal back fails, so
    // the agents are stopped first (dropping the app does that). Rust
    // remembers whether `app` was moved here and drops it at the end if not.
    if !app.quit {
        drop(app);
    }
    let _ = execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste);
    // `try_restore` returns the error instead of printing it like `restore`.
    let _ = ratatui::try_restore();
    result
}

/// Each agent's answer: its model list, or why there is none.
type Answers = Vec<(AgentKind, Result<ModelList, String>)>;

/// Asks the agents with a saved login (in `credentials_dir`) for their models.
type ModelAsker = fn(&Path) -> Answers;

fn ask_agents(credentials_dir: &Path) -> Answers {
    let programs = harness_agents::install::models::Programs::default();
    harness_agents::install::models::ask_all(credentials_dir, &programs)
}

/// Starts an MCP server in the project folder and asks it for its tools.
type McpChecker = fn(&McpServer, &Path) -> Result<Vec<Tool>, String>;

/// The form for a new or changed MCP server.
fn server_form(tr: &I18n, title: &str, text: &str, name: &str, server: &McpConfig) -> Form {
    let (command, variables, sign_in) = tabs::mcp::form_values(server);
    Form::new(title, text, tr.t("mcp.ok"))
        .field(tr.t("mcp.name"), name)
        .field(tr.t("mcp.command_field"), &command)
        .field(tr.t("mcp.variables_field"), &variables)
        .check(tr.t("mcp.sign_in_field"), sign_in)
}

/// Searches the MCP registry.
type McpSearcher = fn(&str) -> Result<Vec<Entry>, String>;

/// Signs in to a web MCP server in the browser: credentials folder, server
/// name, address.
type McpSigner = fn(&Path, &str, &str) -> Result<(), String>;

fn sign_in(credentials_dir: &Path, name: &str, url: &str) -> Result<(), String> {
    use harness_agents::mcp::oauth;
    let tools = oauth::Tools {
        curl: "curl".into(),
        open: &oauth::open_in_browser,
        browser_limit: oauth::BROWSER_LIMIT,
    };
    oauth::login(credentials_dir, name, url, &tools)
}

/// A server being checked: its name, settings and the coming answer.
type Checking = (String, McpConfig, mpsc::Receiver<Result<Vec<Tool>, String>>);

#[derive(Debug)]
struct App {
    tab: Tab,
    /// `~/.harness`: the project list, the language, more translations.
    home: Option<PathBuf>,
    tr: I18n,
    /// The open project.
    project: Option<PathBuf>,
    /// The main window, or one pinned to the open project: that one has no
    /// Projects tab and opens no other project.
    window: Window,
    tasks: Option<TasksTab>,
    roles: Option<RolesTab>,
    skills: Option<SkillsTab>,
    mcp: Option<McpTab>,
    plugins: Option<PluginsTab>,
    retro: Option<RetroTab>,
    /// A skill to open in the editor after this event.
    edit: Option<EditJob>,
    /// An agent to sign in to after this event (the name `harness login` takes),
    /// with the name shown.
    sign_in: Option<(&'static str, &'static str)>,
    /// A program to install in the terminal after this event: its name and
    /// the command.
    tool_install: Option<(&'static str, String)>,
    /// A program to sign in after this event (the GitHub CLI): its name and
    /// its full path.
    tool_sign_in: Option<(&'static str, PathBuf)>,
    /// Agent work has ended (a task's run, a retrospective): the text for the
    /// bell and the system notification after this event.
    notice: Option<String>,
    /// «Triage»: an agent to give the terminal to after this event.
    triage: Option<app::triage::TriageJob>,
    /// Finds the triage agent's program; tests give a fake one.
    triage_finder: harness_agents::triage::Finder,
    projects: ProjectsTab,
    agents: AgentsTab,
    /// Checks which agents are installed; tests give a fake one.
    agent_checker: AgentChecker,
    /// The answer of that check, while it runs.
    agent_check: Option<mpsc::Receiver<Vec<harness_agents::install::catalog::Status>>>,
    /// Checks the other programs the harness needs (Git, Node.js, ...);
    /// tests give a fake one.
    tool_checker: ToolChecker,
    /// The answer of that check, while it runs.
    tool_check: Option<mpsc::Receiver<Vec<ToolStatus>>>,
    /// Runs an agent's install or update command; tests give a fake one.
    installer: Installer,
    /// What that command prints, while it runs.
    install_events: Option<mpsc::Receiver<JobEvent>>,
    /// Asks whether a newer harness is out; tests give a fake one.
    release_checker: ReleaseChecker,
    /// The answer of that check, while it runs.
    release_check: Option<mpsc::Receiver<Result<Option<String>, String>>>,
    /// Installs the newer harness; tests give a fake one.
    updater: Updater,
    /// Runs the fire drill (`harness drill`); tests give a fake one.
    driller: Driller,
    /// Puts a project on GitHub; tests give a fake one.
    github_connector: GitHubConnector,
    /// The answer of that, while it runs.
    github_job: Option<GitHubJob>,
    form: Option<(Purpose, Form)>,
    /// The folder browser, when the system has no folder dialog.
    browser: Option<(Pick, Browser)>,
    /// Use the system's folder dialog (`kdialog`, `zenity`) when there is one.
    native: bool,
    /// Where choosing a folder starts: `~/code` if it exists.
    start_dir: PathBuf,
    /// The last result or problem, shown at the bottom.
    message: Option<Message>,
    /// The message at the bottom on one line, or opened over several (⤢).
    status_view: app::footer::StatusView,
    hits: Hits,
    last_click: Option<(Instant, Target, u16)>,
    /// Builds the agents that run the roles.
    builder: Builder,
    /// Opens a web page in the browser; tests give a fake one.
    url_opener: fn(&str) -> Result<(), String>,
    /// Builds the agent of the retrospective.
    retro_builder: RetroBuilder,
    asker: ModelAsker,
    /// The command that opens a file in Zed without waiting; `None` without Zed.
    viewer: fn(&Path) -> Option<std::process::Command>,
    /// The answers of «Refresh models», while the agents are being asked.
    asking: Option<mpsc::Receiver<Answers>>,
    checker: McpChecker,
    /// «Check» on the MCP tab, while the server is asked.
    checking: Option<Checking>,
    searcher: McpSearcher,
    /// The registry's answer, while it is asked.
    searching: Option<mpsc::Receiver<Result<Vec<Entry>, String>>>,
    signer: McpSigner,
    /// The end of a sign-in in the browser: the server and how it went.
    signing: Option<(String, mpsc::Receiver<Result<(), String>>)>,
    /// A plugin or catalog download, while it runs.
    plugin_job: Option<mpsc::Receiver<PluginJob>>,
    /// The catalog added by itself when there is none.
    official_catalog: String,
    /// The start window is open (see `app/splash.rs`).
    splash: app::splash::Splash,
    /// `q` was pressed once with unsaved changes.
    quit_warned: bool,
    quit: bool,
}

/// The project's file of skill `name`.
fn skill_path(root: &Path, name: &str) -> PathBuf {
    root.join(HARNESS_DIR)
        .join(SKILLS_DIR)
        .join(format!("{name}.md"))
}

#[cfg(test)]
mod tests;
