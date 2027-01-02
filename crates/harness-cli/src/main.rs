//! `harness`: the command line. A thin layer: every real decision lives in
//! `harness-core`, so the TUI can later reuse the same functions.
//!
//! ```text
//! harness init                         prepare .harness/ in the project
//! harness github vgs-prototype         put the project on GitHub (private)
//! harness secret set context7          save a secret an MCP server needs
//! harness secret list                  show the names of the saved secrets
//! harness marketplace add anthropics/claude-plugins-official
//! harness plugin list                  plugins in all added catalogs
//! harness plugin add code-review --role security
//! harness plugin update code-review    take the catalog's newer version
//! harness task new task-001 "Build a CSV parser"
//! harness run task-001                 run roles until someone must look
//! harness approve task-001 --notes "Looks good"
//! harness reject task-001 --to architect --notes "Use serde"
//! harness stop task-001               stop a run in the TUI or another terminal (--now: at once)
//! harness status task-001
//! harness retro task-001               statistics of one task (or --all)
//! harness retro task-001 --suggest     ... and skill proposals from the [retro] agent
//! harness retro show 004               the notes and proposals, with diffs
//! harness retro apply 004 1 3          apply proposals 1 and 3
//! harness tui                          full-screen window: tasks, settings, projects
//! harness doctor                       is everything the harness needs installed?
//! harness drill                        check that the brakes stop a misbehaving agent
//! harness update                       install the newest release (--check: only look)
//! harness mcp-serve                    let an AI agent watch and drive the tasks (MCP server)
//! ```

mod catalogs;
mod cli;
mod decide;
mod doctor;
mod drill;
mod eval;
mod info;
mod login;
#[cfg(test)]
mod parity;
mod retro;
mod secrets;
mod status;
mod tasks;
mod triage;
mod update;
mod waiting;

use std::fs;
use std::path::Path;

use anyhow::{bail, Context, Result};
use clap::Parser;
use harness_agents::install::credentials;
use harness_agents::launcher;
use harness_core::config::projects;
use harness_core::config::CONFIG_FILE;
use harness_core::git::{Repo, HARNESS_DIR};
use harness_core::task::branch;
use harness_core::task::handoff::Verdict;
use harness_core::task::store::TaskStore;
use harness_core::task::TaskState;
use harness_tui::Window;

use crate::cli::{
    Cli, Command, MarketplaceCommand, McpCommand, PluginCommand, RetroCommand, SecretCommand,
    TaskCommand,
};
use crate::decide::{decide, Decision};
use crate::drill::drill;
use crate::info::{agents, models};
use crate::login::login;
use crate::retro::{retro, retro_apply, retro_show};
use crate::secrets::{list_secrets, mcp_login, set_secret};
use crate::status::status;
use crate::tasks::{new_task, run, stop, until_stopped};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let project = &cli.project;
    match cli.command {
        Command::Init => init(project),
        Command::Github { name, public } => github(project, &name, public),
        Command::Login { agent } => login(&agent),
        Command::Secret { command } => secret(command),
        Command::Mcp { command } => mcp(project, command),
        Command::Marketplace { command } => marketplace(command),
        Command::Plugin { command } => plugin(project, command),
        Command::Task { command } => task(project, command),
        Command::Run { task_id } => until_stopped(run(project, &task_id)).await,
        Command::Approve { task_id, to, notes } => {
            let decision = Decision {
                verdict: Verdict::Approved,
                to,
                notes: &notes,
                restore: None,
            };
            decide(project, &task_id, decision)
        }
        Command::Rethink { task_id, notes } => decide::rethink(project, &task_id, &notes),
        Command::Note { task_id, note } => decide::note(project, &task_id, &note),
        Command::Reject {
            task_id,
            to,
            notes,
            restore,
        } => {
            let decision = Decision {
                verdict: Verdict::Rejected,
                to: Some(to),
                notes: &notes,
                restore: restore.as_deref(),
            };
            decide(project, &task_id, decision)
        }
        Command::Stop { task_id, now } => stop(project, &task_id, now),
        Command::Status { task_id } => status(project, &task_id),
        Command::Triage { task_id, agent } => triage::triage(project, task_id.as_deref(), agent),
        Command::Retro(args) => match args.command {
            Some(RetroCommand::Show { number }) => retro_show(project, &number),
            Some(RetroCommand::Apply { number, ids }) => retro_apply(project, &number, &ids),
            None => until_stopped(retro(project, args.task_id.as_deref(), args.suggest)).await,
        },
        Command::Eval { command } => eval::eval(project, command).await,
        Command::Allow {
            role,
            command,
            remove,
        } => retro::allow_command(project, role, &command.join(" "), !remove),
        Command::Models { refresh } => models(refresh),
        Command::Agents => {
            agents();
            Ok(())
        }
        Command::Doctor => doctor::doctor(project),
        Command::Drill => drill().await,
        Command::DrillAgent { heartbeat, helper } => {
            std::process::exit(harness_agents::drill::act_as_agent(&heartbeat, helper))
        }
        Command::Update { check } => update::update(check),
        Command::Tui { pin: false } => {
            // Inside a project it opens that project, anywhere else the last one.
            let start =
                Repo::open(project).map_or_else(|_| project.clone(), |r| r.root().to_path_buf());
            harness_tui::run(&start, Window::Main)
        }
        Command::Tui { pin: true } => {
            // Pinned to the top of the repository, wherever inside it we are.
            let repo = open_repo(project)?;
            harness_tui::run(repo.root(), Window::Pinned)
        }
        Command::McpExec { file } => {
            let error = launcher::exec_server(&file);
            bail!(
                "cannot start the MCP server from {}: {error}",
                file.display()
            )
        }
        Command::McpServe => {
            let repo = open_repo(project)?;
            harness_agents::mcp::serve::run(repo.root()).context("the harness MCP server stopped")
        }
        Command::McpRemote => {
            harness_agents::mcp::remote::run_from_env().map_err(anyhow::Error::msg)
        }
    }
}

/// `harness secret ...`: saves a secret or lists the saved names.
fn secret(command: SecretCommand) -> Result<()> {
    match command {
        SecretCommand::Set { name } => set_secret(&name),
        SecretCommand::List => list_secrets(),
    }
}

/// `harness mcp ...`: signs in to a web MCP server, or forgets the sign-in.
fn mcp(project: &Path, command: McpCommand) -> Result<()> {
    match command {
        McpCommand::Login { name } => mcp_login(project, &name),
        McpCommand::Logout { name } => {
            let dir = credentials::default_dir().context("no home folder found")?;
            harness_agents::mcp::oauth::logout(&dir, &name)?;
            println!("Forgot the sign-in of {name}.");
            Ok(())
        }
    }
}

/// `harness marketplace ...`: adds, lists, updates or removes plugin catalogs.
fn marketplace(command: MarketplaceCommand) -> Result<()> {
    match command {
        MarketplaceCommand::Add { source, name } => {
            catalogs::marketplace_add(&source, name.as_deref())
        }
        MarketplaceCommand::List => catalogs::marketplace_list(),
        MarketplaceCommand::Update { name } => catalogs::marketplace_update(name.as_deref()),
        MarketplaceCommand::Remove { name } => catalogs::marketplace_remove(&name),
    }
}

/// `harness plugin ...`: lists plugins, or adds, updates or removes one in the project.
fn plugin(project: &Path, command: PluginCommand) -> Result<()> {
    match command {
        PluginCommand::List { agent } => catalogs::plugin_list(project, agent),
        PluginCommand::Add {
            name,
            agent,
            role,
            allow_hooks,
            allow_mcp,
        } => catalogs::plugin_add(
            project,
            &name,
            &catalogs::AddOptions {
                agent,
                role,
                allow_hooks,
                allow_mcp,
            },
        ),
        PluginCommand::Update { name } => catalogs::plugin_update(project, &name),
        PluginCommand::Remove { name } => catalogs::plugin_remove(project, &name),
    }
}

/// `harness task new`: creates a task from text or from a file.
fn task(project: &Path, command: TaskCommand) -> Result<()> {
    match command {
        TaskCommand::New {
            task_id,
            description,
            file,
            allow_duplicate,
        } => {
            let description = match (description, file) {
                (Some(text), _) => text,
                (None, Some(file)) => fs::read_to_string(&file)
                    .with_context(|| format!("cannot read {}", file.display()))?,
                (None, None) => bail!("give a description or --file"),
            };
            new_task(project, &task_id, &description, allow_duplicate)
        }
    }
}

/// Opens the project's git repository, or says that `git init` is needed.
pub(crate) fn open_repo(project: &Path) -> Result<Repo> {
    Repo::open(project).context("the project must be a git repository (run `git init`)")
}

/// Opens the task folder `runs/<task_id>`, in the project folder or in the
/// task's own folder (see `branch::task_places`), to change the task. A task
/// that is only in the saved copies (its branch is not checked out) is
/// refused: a change there would never reach git.
pub(crate) fn open_task(repo: &Repo, task_id: &str) -> Result<(TaskStore, TaskState)> {
    let (store, state, saved_copy) = read_task(repo, task_id)?;
    if saved_copy {
        bail!(
            "{task_id} is not on the branch checked out here; only its saved copy is \
             (.git/harness/runs). Check out the branch that holds it to change it; \
             `harness status {task_id}` shows it from anywhere"
        );
    }
    Ok((store, state))
}

/// Like [`open_task`], only to look at the task: it may also come from the
/// saved copies (then the third value is `true`).
pub(crate) fn read_task(repo: &Repo, task_id: &str) -> Result<(TaskStore, TaskState, bool)> {
    let place = branch::task_places(repo)?
        .into_iter()
        .find(|place| place.id == task_id);
    let saved_copy = place.as_ref().is_some_and(branch::TaskPlace::is_saved_copy);
    let runs = place.map_or_else(|| repo.runs_dir(), |place| place.runs_dir());
    let (store, state) =
        TaskStore::open(&runs, task_id).with_context(|| format!("cannot open task {task_id}"))?;
    Ok((store, state, saved_copy))
}

/// `harness init`: creates the git repository and `.harness/harness.toml` if
/// they are missing; an existing config is left as it is.
pub(crate) fn init(project: &Path) -> Result<()> {
    let done = projects::init(project)?;
    let config = project.join(HARNESS_DIR).join(CONFIG_FILE);
    if done.created_git {
        println!("Created a git repository in {}.", project.display());
    }
    if done.created_config {
        println!("Created {}.", config.display());
    } else {
        println!("{} already exists, left as it is.", config.display());
    }
    Ok(())
}

/// `harness github`: puts the project on GitHub, see
/// `harness_agents::github::connect`.
fn github(project: &Path, name: &str, public: bool) -> Result<()> {
    let root = open_repo(project)?.root().to_path_buf();
    let repo = harness_agents::github::connect(&root, name, !public)
        .map_err(|error| anyhow::anyhow!(harness_core::text::safe(&error)))?;
    println!("The project is on GitHub: https://github.com/{repo}");
    println!("Every finished task now becomes a pull request there.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_core::task::handoff::Role;
    use harness_core::task::Stage;

    #[test]
    fn init_then_new_task() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        init(dir.path()).unwrap();
        init(dir.path()).unwrap(); // a second time changes nothing
        new_task(dir.path(), "task-001", "Build a parser", false).unwrap();

        assert_eq!(repo.changed_files().unwrap(), Vec::<String>::new());
        let (_, state) = open_task(&repo, "task-001").unwrap();
        assert_eq!(state.stage, Stage::Working(Role::Architect));
    }

    #[test]
    fn a_task_on_a_branch_not_checked_out_is_shown_but_not_changed() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        init(dir.path()).unwrap();
        let base = repo.current_branch().unwrap().unwrap();
        repo.create_branch("qf1-a").unwrap();
        new_task(dir.path(), "task-001", "Build a parser", false).unwrap();
        repo.switch_branch(&base).unwrap();

        let (_, state, saved_copy) = read_task(&repo, "task-001").unwrap();
        let error = open_task(&repo, "task-001").unwrap_err().to_string();

        assert_eq!(state.stage, Stage::Working(Role::Architect));
        assert!(saved_copy);
        assert!(
            error.contains("Check out the branch that holds it"),
            "{error}"
        );
        status(dir.path(), "task-001").unwrap();
    }
}
