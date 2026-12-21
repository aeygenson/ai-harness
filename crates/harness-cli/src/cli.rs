//! The command line itself: every `harness` subcommand and its options, as
//! `clap` reads them, plus the parsers for role names.

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use harness_core::config::AgentKind;
use harness_core::task::handoff::{NextStep, Role};

#[derive(Parser)]
#[command(
    name = "harness",
    version,
    about = "Runs a team of AI roles on a project"
)]
pub(crate) struct Cli {
    /// The project folder (a git repository).
    #[arg(short = 'C', long, default_value = ".", global = true)]
    pub(crate) project: PathBuf,
    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Create .harness/ with a default harness.toml and commit it.
    Init,
    /// Put the project on GitHub: make the repository NAME (or `owner/name`)
    /// if it is not there, write [github] into harness.toml and push the
    /// main branch. Needs the GitHub CLI, signed in.
    Github {
        /// The repository, for example `vgs-prototype` or `lisa/vgs-prototype`.
        name: String,
        /// Make a new repository public (everyone can see it); private by default.
        #[arg(long)]
        public: bool,
    },
    /// Save an agent's login (outside the project, never in git). Hidden:
    /// agents are signed in on the TUI's Agents tab, which runs this in its
    /// terminal.
    #[command(hide = true)]
    Login {
        /// `claude`, `codex`, `deepseek`, `nvidia`, `antigravity`, `cursor`, `muse` or `gemini` (hidden agent).
        agent: String,
    },
    /// Secrets for MCP servers, such as API keys (outside the project, never in git).
    Secret {
        #[command(subcommand)]
        command: SecretCommand,
    },
    /// MCP servers on the web that want a sign-in in the browser (OAuth).
    Mcp {
        #[command(subcommand)]
        command: McpCommand,
    },
    /// Plugin catalogs, for all projects (kept in ~/.harness/).
    Marketplace {
        #[command(subcommand)]
        command: MarketplaceCommand,
    },
    /// Plugins of this project, copied from the catalogs.
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },
    /// Work with tasks.
    Task {
        #[command(subcommand)]
        command: TaskCommand,
    },
    /// Run roles until the task is done or needs the user. A task stopped in the
    /// TUI continues with the role that was stopped (or was next). A done
    /// task of a project on GitHub is pushed and becomes a pull request.
    Run { task_id: String },
    /// Accept the work and send it on. At the round limit, sending it to a
    /// role first gives the task 5 more rounds.
    Approve {
        task_id: String,
        /// Who works next: a role or `done`. Usually chosen automatically.
        #[arg(long, value_parser = parse_next)]
        to: Option<NextStep>,
        #[arg(long, default_value = "")]
        notes: String,
    },
    /// Send the work back to a role.
    Reject {
        task_id: String,
        #[arg(long, value_parser = parse_next)]
        to: NextStep,
        #[arg(long)]
        notes: String,
        /// First make the code outside .harness/ as it was after this step,
        /// for example `round-01/01-architect` (see `harness status`), with a
        /// new commit; later commits and the task's history stay.
        #[arg(long)]
        restore: Option<String>,
    },
    /// Leave a note for the role a task is with (for example after it failed
    /// twice): its next run reads it, until its step is accepted. Replaces an
    /// earlier note.
    Note {
        task_id: String,
        /// What the role should know, for example a correction of an earlier note.
        note: String,
    },
    /// Ask the architect to stop patching and propose a different approach, for
    /// a waiting task that keeps going round in circles. The harness does this
    /// by itself when one role sends the work back 3 times in a row.
    Rethink {
        task_id: String,
        /// What the architect should know, for example what keeps going wrong.
        #[arg(long, default_value = "")]
        notes: String,
    },
    /// Ask the harness that runs a task in this project (in the TUI or another
    /// terminal) to stop after the running role, or at once with --now.
    Stop {
        task_id: String,
        /// Stop the running agent at once; its unfinished work is kept.
        #[arg(long)]
        now: bool,
    },
    /// Show where a task is and its history, also for a task whose branch is not
    /// checked out (read from its saved copy in .git/harness/runs).
    Status { task_id: String },
    /// Start your own agent (Claude Code, Codex or Cursor) in this terminal to
    /// find out why a task went wrong. It reads the task's files and logs and
    /// says what to do next; it changes nothing until you agree.
    Triage {
        /// The task to look into; without it the agent asks.
        task_id: Option<String>,
        /// `claude`, `codex` or `cursor`; by default the first one installed.
        #[arg(long)]
        agent: Option<AgentKind>,
    },
    /// Count what happened in a task (or in all tasks) and save it in
    /// .harness/retros/<NNN>/; with --suggest also ask for skill proposals.
    Retro(RetroArgs),
    /// Check whether a piece of text (a skill, the common rules) makes a
    /// role's work better: plan an eval of a finished step, show its report.
    Eval {
        #[command(subcommand)]
        command: crate::eval::EvalCommand,
    },
    /// Let the role that runs checks (security) also run COMMAND, for example
    /// `harness allow-command security trivy fs` (see «Refused actions» in
    /// `harness retro`). Saved in harness.toml as `extra_commands` and
    /// committed. Only Claude Code allows commands one by one.
    #[command(name = "allow-command")]
    Allow {
        /// The role: `security`.
        #[arg(value_parser = parse_role)]
        role: Role,
        /// The command: a program and up to two more words, such as `trivy fs`.
        #[arg(required = true)]
        command: Vec<String>,
        /// Take the command away again.
        #[arg(long)]
        remove: bool,
    },
    /// A full-screen window with tabs: tasks, role settings, projects.
    /// Without `--pin` it is the main window (one per user, all projects);
    /// with `--pin` it stays on the project folder (one per project).
    Tui {
        /// Pin the window to the project (this folder or `-C`): for a terminal
        /// inside Claude Code or Codex. It cannot switch projects, and it can
        /// be open next to the main window and to windows pinned elsewhere.
        #[arg(long)]
        pin: bool,
    },
    /// The models (and effort levels) each agent offers, as last asked.
    Models {
        /// Ask every agent with a saved login again first.
        #[arg(long)]
        refresh: bool,
    },
    /// Which agents of the catalog are installed here, their versions and
    /// logins, and how to install or update them.
    Agents,
    /// Is everything the harness needs here? Programs (Git, Node.js, ...)
    /// and agents, with what to do about anything missing; inside a project
    /// also whether Security checks the work with another agent or model.
    Doctor,
    /// Fire drill: make a pretend agent misbehave in a temporary folder and
    /// check that the harness's brakes stop it (forbidden and protected
    /// files, git commit, git settings and hooks, round limit, time limit,
    /// «Stop now»). Touches no project and uses no subscription.
    Drill,
    /// Used by `harness drill`: the pretend agent of its process drills.
    #[command(name = "drill-agent", hide = true)]
    DrillAgent {
        heartbeat: PathBuf,
        #[arg(long)]
        helper: bool,
    },
    /// Update the harness to the newest release from GitHub (built from source:
    /// pull and rebuild its git folder); with --check, only say whether there
    /// is a newer one. The installer is needed only for the first install.
    Update {
        /// Only check, do not install.
        #[arg(long)]
        check: bool,
    },
    /// Let an AI agent watch and drive this project's tasks: an MCP server on
    /// standard input and output (read tasks, steps, logs, statistics and
    /// settings; create a task, start and stop its roles).
    #[command(name = "mcp-serve")]
    McpServe,
    /// Used by Codex: start an MCP server from its private settings file.
    #[command(name = "mcp-exec", hide = true)]
    McpExec { file: PathBuf },
    /// Used by the agents: the bridge to an MCP server on the web.
    #[command(name = "mcp-remote", hide = true)]
    McpRemote,
}

#[derive(clap::Args)]
#[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
pub(crate) struct RetroArgs {
    #[arg(required_unless_present = "all", conflicts_with = "all")]
    pub(crate) task_id: Option<String>,
    /// All tasks of the project.
    #[arg(long)]
    pub(crate) all: bool,
    /// Also let the [retro] agent read the history and propose skill changes.
    #[arg(long)]
    pub(crate) suggest: bool,
    #[command(subcommand)]
    pub(crate) command: Option<RetroCommand>,
}

#[derive(Subcommand)]
pub(crate) enum RetroCommand {
    /// Show a retrospective's notes and proposals, with the changes they make.
    Show { number: String },
    /// Apply the chosen proposals, for example `harness retro apply 004 1 3`.
    Apply {
        number: String,
        #[arg(required = true)]
        ids: Vec<u32>,
    },
}

#[derive(Subcommand)]
pub(crate) enum SecretCommand {
    /// Save a secret; harness.toml uses it as "secret:<name>".
    Set { name: String },
    /// Show the names of the saved secrets (never their values).
    List,
}

#[derive(Subcommand)]
pub(crate) enum McpCommand {
    /// Sign in to [mcp.<name>] (auth = "oauth") in the browser, once; the
    /// harness keeps the tokens in ~/.harness/credentials/oauth/.
    Login { name: String },
    /// Forget the sign-in of [mcp.<name>].
    Logout { name: String },
}

#[derive(Subcommand)]
pub(crate) enum MarketplaceCommand {
    /// Add a catalog: `owner/repo` on GitHub, a git address or a local folder.
    Add {
        source: String,
        /// Use this name instead of the one in the catalog.
        #[arg(long)]
        name: Option<String>,
    },
    /// Show the added catalogs.
    List,
    /// Download the newest version of one or all catalogs.
    Update { name: Option<String> },
    /// Forget a catalog (plugins already in projects stay).
    Remove { name: String },
}

#[derive(Subcommand)]
pub(crate) enum PluginCommand {
    /// Show the plugins of all added catalogs.
    List {
        /// Only plugins for `claude` or `codex`.
        #[arg(long)]
        agent: Option<AgentKind>,
    },
    /// Copy a plugin into the project: `name` or `name@catalog`.
    Add {
        name: String,
        /// `claude` or `codex`, when the catalog has the plugin for both.
        #[arg(long)]
        agent: Option<AgentKind>,
        /// Also give it to this role.
        #[arg(long, value_parser = parse_role)]
        role: Option<Role>,
        /// Allow the plugin's hooks (commands that run by themselves).
        #[arg(long)]
        allow_hooks: bool,
        /// Allow the plugin's own MCP or LSP servers.
        #[arg(long)]
        allow_mcp: bool,
    },
    /// Take the newer version from its catalog and show what changed.
    Update { name: String },
    /// Remove a plugin from the project and from every role.
    Remove { name: String },
}

#[derive(Subcommand)]
pub(crate) enum TaskCommand {
    /// Create a task. The description comes as text or from a file.
    New {
        task_id: String,
        description: Option<String>,
        #[arg(long, conflicts_with = "description")]
        file: Option<PathBuf>,
        /// Create it even if an unfinished task has the same text.
        #[arg(long)]
        allow_duplicate: bool,
    },
}

/// `architect`, `developer`, ... or `done`: the same words as in handoff.json.
fn parse_next(text: &str) -> Result<NextStep, String> {
    if text == "done" {
        return Ok(NextStep::Done);
    }
    text.parse()
        .map(NextStep::To)
        .map_err(|_not_a_role| format!("{text:?} is not a role or `done`"))
}

/// `architect`, `developer`, `tester` or `security`.
fn parse_role(text: &str) -> Result<Role, String> {
    match text.parse() {
        Ok(role) if role != Role::Human => Ok(role),
        _ => Err(format!("{text:?} is not a role")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_step_words_are_the_handoff_words() {
        assert_eq!(parse_next("tester"), Ok(NextStep::To(Role::Tester)));
        assert_eq!(parse_next("done"), Ok(NextStep::Done));
        parse_next("boss").unwrap_err();
    }

    #[test]
    fn the_command_line_is_valid() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }
}
