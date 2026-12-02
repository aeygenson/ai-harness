//! The Agents tab: the catalog of console agents, with the ones installed on
//! this computer marked (see `harness_agents::install::catalog`), and the
//! other programs the harness needs. It does not need an open project: agents
//! are installed on the computer, not in a project.

use ratatui::crossterm::event::KeyCode;

use harness_agents::install::catalog::{self, Action, Status, CATALOG};
use harness_agents::install::credentials;
use harness_agents::install::tools::ToolStatus;
use harness_core::config::AgentKind;

use super::release::HarnessRelease;

#[derive(Debug)]
pub struct AgentsTab {
    /// One per catalog entry, in the catalog's order.
    pub statuses: Vec<Status>,
    /// The computer was checked at least once.
    pub known: bool,
    /// A check runs in the background.
    pub checking: bool,
    pub selected: usize,
    /// A program of the «Computer» panel is chosen instead of an agent: its
    /// place in `tools`.
    pub tool: Option<usize>,
    /// The install or update that runs or ran last, with what it printed.
    pub job: Option<Job>,
    /// The other programs the harness needs; empty until they were checked.
    pub tools: Vec<ToolStatus>,
    /// The harness's own version and whether a newer one is out.
    pub release: HarnessRelease,
}

/// A command started from the tab, with what it printed.
#[derive(Debug)]
pub struct Job {
    pub name: &'static str,
    pub kind: JobKind,
    pub command: String,
    pub lines: Vec<String>,
    /// `None` while it runs.
    pub done: Option<Result<(), String>>,
}

/// What a [`Job`] does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    /// Installs, updates or removes an agent or another program.
    Agent(Action),
    /// Updates the harness itself.
    HarnessUpdate,
    /// The fire drill of the harness's brakes (`harness drill`).
    Drill,
}

/// The most lines of a command's output kept.
const KEEP_LINES: usize = 500;

impl Job {
    pub fn running(&self) -> bool {
        self.done.is_none()
    }

    /// The translation key of the job's title: running, done or failed.
    pub fn status_key(&self) -> &'static str {
        match (self.kind, &self.done) {
            (JobKind::Drill, None) => "agents.drill_running",
            (JobKind::Drill, Some(Ok(()))) => "agents.drill_passed",
            (JobKind::Drill, Some(Err(_))) => "agents.drill_failed",
            (_, None) => "agents.job_running",
            (_, Some(Err(_))) => "agents.job_failed",
            (JobKind::Agent(Action::Install), Some(Ok(()))) => "agents.job_installed",
            (JobKind::Agent(Action::Update) | JobKind::HarnessUpdate, Some(Ok(()))) => {
                "agents.job_updated"
            }
            (JobKind::Agent(Action::Remove), Some(Ok(()))) => "agents.job_removed",
        }
    }

    pub fn push(&mut self, line: String) {
        self.lines.push(line);
        if self.lines.len() > KEEP_LINES {
            self.lines.drain(..self.lines.len() - KEEP_LINES);
        }
    }
}

impl AgentsTab {
    pub fn new() -> Self {
        let statuses = CATALOG
            .iter()
            .map(|entry| Status {
                entry: *entry,
                path: None,
                version: None,
                problem: None,
                login: None,
            })
            .collect();
        Self {
            statuses,
            known: false,
            checking: false,
            selected: 0,
            tool: None,
            job: None,
            tools: Vec::new(),
            release: HarnessRelease::of_this_program(),
        }
    }

    /// The answer of a check.
    pub fn checked(&mut self, statuses: Vec<Status>) {
        self.checking = false;
        if !statuses.is_empty() {
            self.statuses = statuses;
            self.known = true;
        }
        self.selected = self.selected.min(self.statuses.len().saturating_sub(1));
    }

    pub fn current(&self) -> Option<&Status> {
        self.statuses.get(self.selected)
    }

    /// The answer of the check of the other programs.
    pub fn tools_checked(&mut self, tools: Vec<ToolStatus>) {
        self.tools = tools;
        // The list can be shorter now; then the agent is chosen again.
        if self.tool.is_some_and(|index| index >= self.tools.len()) {
            self.tool = None;
        }
    }

    /// The program chosen in the «Computer» panel, if one is.
    pub fn current_tool(&self) -> Option<&ToolStatus> {
        self.tools.get(self.tool?)
    }

    /// The chosen program and the command «Install» would run for it: only
    /// when it is missing or too old (not when it is only signed out), while nothing else runs, and when there
    /// is a command for this system.
    pub fn tool_step(&self) -> Option<(&ToolStatus, String)> {
        if self.checking || self.job.as_ref().is_some_and(Job::running) {
            return None;
        }
        let status = self.current_tool()?;
        if !status.needs_install() {
            return None;
        }
        Some((status, status.tool.install_command()?))
    }

    /// What «Install»/«Update» (or, with `remove`, «Remove») would do for
    /// the selected agent, with the command: only once the computer was
    /// checked, while nothing else runs, and when there is a command for
    /// this system.
    pub fn next_step(&self, remove: bool) -> Option<(&Status, Action, String)> {
        if self.tool.is_some()
            || !self.known
            || self.checking
            || self.job.as_ref().is_some_and(Job::running)
        {
            return None;
        }
        let status = self.current()?;
        if remove {
            return Some((status, Action::Remove, status.removal()?));
        }
        let (action, command) = status.action()?;
        Some((status, action, command?))
    }

    /// The version «Update Harness» would install: only while nothing else runs.
    pub fn harness_update(&self) -> Option<&str> {
        if self.job.as_ref().is_some_and(Job::running) {
            return None;
        }
        self.release.available()
    }

    /// The agent «Sign in» would sign in to: one the harness runs and that
    /// is installed, once the computer was checked and while nothing runs.
    pub fn sign_in_target(&self) -> Option<&Status> {
        if self.tool.is_some()
            || !self.known
            || self.checking
            || self.job.as_ref().is_some_and(Job::running)
        {
            return None;
        }
        self.current()
            .filter(|status| status.entry.runs() && status.installed())
    }

    /// The chosen program «Sign in» would sign in, with its path: one that
    /// has a login (the GitHub CLI) and is installed, while nothing runs.
    pub fn tool_sign_in(&self) -> Option<(&ToolStatus, &std::path::Path)> {
        if self.checking || self.job.as_ref().is_some_and(Job::running) {
            return None;
        }
        let status = self.current_tool()?;
        status.signed_in?;
        Some((status, status.path.as_deref()?))
    }

    /// Looks again which agents have a saved login (after «Sign in»).
    pub fn reload_logins(&mut self, credentials_dir: &std::path::Path) {
        for status in &mut self.statuses {
            if let Ok(agent) = status.entry.id.parse::<AgentKind>() {
                status.login = Some(credentials::has_login(credentials_dir, agent));
            }
        }
    }

    /// The agents ready for a role: installed, with a saved login.
    pub fn ready(&self) -> Option<std::collections::BTreeSet<AgentKind>> {
        self.known.then(|| {
            self.statuses
                .iter()
                .filter(|s| s.ready())
                .filter_map(|s| s.entry.id.parse::<AgentKind>().ok())
                .collect()
        })
    }

    pub fn select(&mut self, index: usize) {
        if index < self.statuses.len() {
            self.selected = index;
            self.tool = None;
        }
    }

    /// Chooses the program at `index` of the «Computer» panel.
    pub fn select_tool(&mut self, index: usize) {
        if index < self.tools.len() {
            self.tool = Some(index);
        }
    }

    /// Moves the choice up or down. The agents and the programs below them
    /// count as one list: going down past the last agent reaches the programs.
    pub fn move_by(&mut self, delta: isize) {
        let agents = self.statuses.len();
        let now = self.tool.map_or(self.selected, |index| agents + index);
        let last = (agents + self.tools.len()).saturating_sub(1);
        let next = now.saturating_add_signed(delta).min(last);
        if next < agents {
            self.select(next);
        } else {
            self.select_tool(next - agents);
        }
    }

    pub fn on_key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_by(1),
            _ => {}
        }
    }
}

/// Checks the computer: which agents are installed, their versions, logins.
pub type AgentChecker = fn(Option<&std::path::Path>) -> Vec<Status>;

pub fn check(credentials_dir: Option<&std::path::Path>) -> Vec<Status> {
    catalog::check_all(credentials_dir)
}

/// Checks the other programs the harness needs (Git, Node.js, ...).
pub type ToolChecker = fn() -> Vec<ToolStatus>;

/// What a running install or update sends: a line it printed, or its end.
#[derive(Debug)]
pub enum JobEvent {
    Line(String),
    Done(Result<(), String>),
}

/// Runs an install or update command; tests give a fake one.
pub type Installer = fn(&str, &std::sync::mpsc::Sender<JobEvent>);

pub fn install(command: &str, tx: &std::sync::mpsc::Sender<JobEvent>) {
    let result = catalog::run_command(command, |line| {
        let _ = tx.send(JobEvent::Line(line));
    });
    let _ = tx.send(JobEvent::Done(result));
}
