//! Runs a role with Meta's Muse Code (`muse exec --json`), with its settings in a temporary folder.
//!
//! How a role is kept to its rights (compare docs/design.md, section 5.4d):
//! - an empty environment plus a short whitelist (see `process`), so no
//!   `META_API_KEY` from the user's shell reaches the agent: the role is paid
//!   by the subscription the user signed in to with `muse login`;
//! - `XDG_CONFIG_HOME` points at a private folder in `~/.harness/tmp/`,
//!   outside the project and outside the system's temporary folder (which
//!   Muse's sandbox lets commands write), deleted after the role. It holds
//!   only our `muse/settings.json` (the role's own MCP servers), so nothing of
//!   the user's own Muse setup is used. The prompt is a file in the same
//!   folder, not an argument. Every program the agent runs sees this folder
//!   too, so `gh` finds no login there;
//! - Muse's own sandbox (Seatbelt on macOS, bubblewrap on Linux, its own on
//!   Windows) lets a command write only into the project and a temporary
//!   folder, and keeps `.git` read-only, so no role can commit. `git push`
//!   only reads `.git`, so git itself is told to refuse pushes (see
//!   `config::refuse_push`). Roles without network get
//!   `--sandbox-network restricted`. Headless mode has nobody to ask, so
//!   approvals are off (`--approval-mode never`) and the sandbox is the limit;
//!   Muse has no deny list the harness can fill, so the git check after the
//!   role is what enforces which files a role may change;
//! - `--contributor-mode off` on every run: Muse turns it on for subscribers,
//!   and then Meta may train its models on the project's code.

mod config;
mod output;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use harness_core::config::AgentKind;
use harness_core::mcp::McpServer;
use harness_core::task::agent::{AgentOutcome, AgentRunner, RoleJob};
use harness_core::task::handoff::Role;

use crate::process::{self, failed};
use crate::role_settings::RoleSettings;
use config::{refuse_push, settings_json};
use output::outcome;

/// The name of Muse Code's program on every system.
pub const PROGRAM: &str = "muse";

/// The models Muse Code offers, from Meta's documentation (December 2026).
/// `muse` has no command that lists them, so they are written here; the
/// first is Muse's documented default.
pub const MODELS: [&str; 3] = ["muse-spark-1.2", "muse-spark-1.3", "muse-wonder-1.0"];

/// Muse's reasoning levels, weakest first. `none` is left out (Meta's own
/// models refuse it) and so is `ultra` (Muse lowers it where a model does
/// not take it, so the level chosen is not the level used).
pub const EFFORTS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

/// The level Muse uses when none is chosen, by Meta's documentation.
pub const DEFAULT_EFFORT: &str = "high";

/// The file in the temporary folder that holds the role's prompt.
const PROMPT_FILE: &str = "prompt.md";

/// Runs a role with Muse Code, logged in with Muse's own login.
#[derive(Debug, Clone)]
pub struct Muse {
    program: PathBuf,
    /// Where the role's private config folder is made: `~/.harness/tmp`.
    config_parent: PathBuf,
    /// Model, effort, MCP servers and time limit of each role (no plugins).
    settings: RoleSettings,
}

impl Muse {
    /// Muse Code running each role with its `settings`.
    pub fn new(settings: RoleSettings) -> Self {
        Self {
            program: PathBuf::from(PROGRAM),
            config_parent: config_parent(),
            settings,
        }
    }

    /// Uses `program` instead of `muse`; tests pass a fake program.
    pub fn with_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.program = program.into();
        self
    }

    /// Makes the config folders in `parent`; tests pass a temporary folder,
    /// so they never touch the real `~/.harness`.
    pub fn with_config_parent(mut self, parent: impl Into<PathBuf>) -> Self {
        self.config_parent = parent.into();
        self
    }

    /// Builds the full command for one job, without running it. `config_dir`
    /// is the temporary folder prepared by `prepare_config`.
    pub fn command(&self, job: &RoleJob, config_dir: &Path) -> Command {
        let mut command = process::base_command(&self.program, &job.project_dir);
        let network = if job.role.spec().network {
            "unrestricted"
        } else {
            "restricted"
        };
        command.env("XDG_CONFIG_HOME", config_dir);
        refuse_push(&mut command);
        command
            .args(["exec", "--json", "--workspace"])
            .arg(&job.project_dir)
            .args(["--approval-mode", "never", "--disable-request-user-input"])
            .args(["--sandbox-network", network])
            // Never let Meta train on the project's code.
            .args(["--contributor-mode", "off"])
            // Without it Muse also loads the user's own Claude Code skills.
            .arg("--no-foreign-personal-context")
            // The harness keeps its own log; a role is never resumed.
            .arg("--no-session-log");
        if let Some(model) = self.settings.model(job.role) {
            command.args(["--model", model]);
        }
        if let Some(effort) = self.settings.effort(job.role) {
            command.args(["--reasoning-effort", effort]);
        }
        command
            .arg("--prompt-file")
            .arg(config_dir.join(PROMPT_FILE));
        command
    }

    /// Makes the temporary config folder with the role's `muse/settings.json`
    /// and the prompt. It is deleted when the returned value is dropped.
    fn prepare_config(&self, role: Role, prompt: &str) -> io::Result<tempfile::TempDir> {
        let dir = config_folder(&self.config_parent, self.settings.servers(role))?;
        fs::write(dir.path().join(PROMPT_FILE), prompt)?;
        Ok(dir)
    }
}

/// `~/.harness/tmp`, or the system's temporary folder when there is no home folder.
pub fn config_parent() -> PathBuf {
    harness_platform::home::harness_dir().map_or_else(std::env::temp_dir, |dir| dir.join("tmp"))
}

/// A private config folder in `parent` with `muse/settings.json` holding
/// `servers`; deleted when the returned value is dropped. Also used to
/// check a login the way a role will see it.
pub fn config_folder(parent: &Path, servers: &[McpServer]) -> io::Result<tempfile::TempDir> {
    fs::create_dir_all(parent)?;
    // `tempdir_in` makes a folder only the user can open, so secrets may be here.
    let dir = tempfile::Builder::new()
        .prefix("muse-")
        .tempdir_in(parent)?;
    let muse = dir.path().join("muse");
    fs::create_dir(&muse)?;
    // Always written, so a server of the user's own never gets through.
    fs::write(muse.join("settings.json"), settings_json(servers))?;
    Ok(dir)
}

/// `muse usage` started the way a role starts `muse` (empty environment,
/// our config folder): it needs a login and sends no prompt, so it shows
/// whether a role will find the login.
pub fn usage_command(program: &Path, config_dir: &Path) -> Command {
    let mut command = process::base_command(program, config_dir);
    command.env("XDG_CONFIG_HOME", config_dir).arg("usage");
    command
}

impl AgentRunner for Muse {
    async fn run(&self, job: &RoleJob) -> AgentOutcome {
        let log = self.settings.header(AgentKind::Muse, job);
        let config_dir = match self.prepare_config(job.role, &job.prompt) {
            Ok(dir) => dir,
            Err(e) => return failed(log, format!("cannot prepare Muse Code's settings: {e}")),
        };
        // The prompt is in a file; standard input stays empty.
        let secrets = self.settings.server_secrets(job.role);
        let result = process::run(
            self.command(job, config_dir.path()),
            "",
            self.settings.timeout(),
            &secrets,
            &job.stop,
        )
        .await;
        drop(config_dir);
        let result = process::hide_secrets(result, secrets);
        outcome(log, result)
    }
}

#[cfg(test)]
mod tests;
