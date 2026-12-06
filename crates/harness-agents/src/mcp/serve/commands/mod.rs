//! Tools that run one `harness` command and return what it printed: the
//! ones that only read (`reading`) and the ones that change settings
//! (`changing`).
//!
//! They start the `harness` program itself, as `drill` does, so an agent
//! sees exactly what the person would see on the command line, and the
//! command checks what it is given just as it does for the person.

mod changing;
mod reading;

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use harness_core::git::Repo;
use harness_core::secret::{hide, Secret};
use harness_core::task::run_lock;
use harness_core::text::safe;
use serde_json::Value;

use super::read::{tail, LOG_TAIL_CHARS};
use super::tools::{CallError, Folders};
use crate::install::credentials;
use crate::install::models::finish_within;

/// The longest one command may take. Adding a large plugin catalog from
/// GitHub takes well under a minute; agents give up on a tool call after a
/// few minutes.
const TIME_LIMIT: Duration = Duration::from_secs(120);

/// The tool list entries of these tools.
pub(super) fn definitions() -> Vec<Value> {
    let mut tools = reading::definitions();
    tools.extend(changing::definitions());
    tools
}

/// Runs the tool `name` when it is one of these; `None` for any other tool.
pub(super) fn call(
    folders: &Folders<'_>,
    name: &str,
    arguments: &Value,
) -> Option<Result<String, CallError>> {
    let words = reading::words(name, arguments).or_else(|| changing::words(name, arguments))?;
    let words = match words {
        Ok(words) => words,
        Err(error) => return Some(Err(error)),
    };
    if changing::commits_to_project(name) {
        if let Err(error) = refuse_while_running(folders.root) {
            return Some(Err(error));
        }
    }
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    Some(run(folders.harness, Some(folders.root), &words).map_err(CallError::Failed))
}

/// Refuses while a run works in the project: it switches branches and
/// commits there, so a settings commit would land in the middle of its work.
/// A folder that is not a git repository yet has no run.
fn refuse_while_running(root: &Path) -> Result<(), CallError> {
    let Ok(repo) = Repo::open(root) else {
        return Ok(());
    };
    match run_lock::working(&repo) {
        Ok(None) => Ok(()),
        Ok(Some(working)) => Err(CallError::Failed(format!(
            "{} is running in this project; wait until it stops (wait_for_change), then try again",
            working.task
        ))),
        Err(error) => Err(CallError::Failed(error.to_string())),
    }
}

/// Runs `harness` with `words` (in the project `root`, when given) and
/// returns what it printed. `Err` holds the lines too when it failed, or
/// why the program could not start or was stopped.
///
/// It may take at most [`TIME_LIMIT`]: the server answers one call at a
/// time, so a command waiting on the network or a question must not keep
/// `stop_run` waiting. Git may not ask for a password or open a sign-in
/// window, since nobody would see it.
pub(super) fn run(harness: &Path, root: Option<&Path>, words: &[&str]) -> Result<String, String> {
    run_within(harness, root, words, TIME_LIMIT)
}

/// [`run`] with its own time limit, so a test need not wait two minutes.
fn run_within(
    harness: &Path,
    root: Option<&Path>,
    words: &[&str],
    limit: Duration,
) -> Result<String, String> {
    let mut command = Command::new(harness);
    if let Some(root) = root {
        // Also the working folder, so a relative path (a catalog folder)
        // means what it means for the person in the project.
        command.arg("-C").arg(root).current_dir(root);
    }
    command
        .args(words)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never");
    let finished = finish_within(command, "", limit)?;
    let printed = format!("{}{}", finished.stdout, finished.stderr);
    let secrets = credentials::default_dir().map_or_default(|dir| credentials::saved_secrets(&dir));
    let secrets: Vec<&str> = secrets.iter().map(Secret::expose).collect();
    // Shown to an agent: no secrets, no control characters, not too long.
    let printed = tail(&safe(&hide(printed.trim_end(), &secrets)), LOG_TAIL_CHARS).0;
    if finished.status.success() {
        Ok(printed)
    } else {
        Err(printed)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn folders<'a>(root: &'a Path, harness: &'a Path) -> Folders<'a> {
        Folders {
            root,
            harness,
            harness_dir: root,
        }
    }

    #[test]
    fn each_tool_runs_its_harness_command_in_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let saved_args = dir.path().join("args.txt");
        let script = format!("save-args {}\nprint done\n", saved_args.display());
        let harness = harness_fake::install(dir.path(), "harness", &script);
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let cases = [
            ("list_secrets", json!({}), "secret\nlist"),
            ("list_catalogs", json!({}), "marketplace\nlist"),
            ("list_plugins", json!({}), "plugin\nlist"),
            (
                "list_plugins",
                json!({"agent": "codex"}),
                "plugin\nlist\n--agent\ncodex",
            ),
            ("read_retro", json!({"number": "004"}), "retro\nshow\n004"),
            ("list_models", json!({}), "models"),
            ("list_agents", json!({}), "agents"),
            ("doctor", json!({}), "doctor"),
            ("eval_show", json!({}), "eval\nshow"),
            (
                "eval_show",
                json!({"eval_id": "eval-002"}),
                "eval\nshow\neval-002",
            ),
            ("init_project", json!({}), "init"),
        ];
        for (name, arguments, expected) in cases {
            let answer = call(&folders(&root, &harness), name, &arguments).unwrap();

            assert_eq!(answer, Ok("done".to_string()), "{name}");
            let saved = std::fs::read_to_string(&saved_args).unwrap();
            let want = format!("-C\n{}\n{expected}", root.display());
            assert_eq!(saved.trim_end(), want, "{name}");
        }
    }

    #[test]
    fn another_tool_is_not_one_of_these() {
        let root = Path::new("/project");
        assert!(call(&folders(root, root), "create_task", &json!({})).is_none());
    }

    #[test]
    fn arguments_that_could_become_options_are_refused() {
        let root = Path::new("/project");
        let folders = folders(root, root);
        for (name, arguments) in [
            ("read_retro", json!({"number": "--all"})),
            ("read_retro", json!({})),
            ("list_plugins", json!({"agent": "--help"})),
            ("eval_show", json!({"eval_id": "../x"})),
        ] {
            let answer = call(&folders, name, &arguments).unwrap();
            assert!(
                matches!(answer, Err(CallError::BadArguments(_))),
                "{name}: {answer:?}"
            );
        }
    }

    #[test]
    fn a_failed_command_is_an_error_with_its_lines() {
        let dir = tempfile::tempdir().unwrap();
        let harness =
            harness_fake::install(dir.path(), "harness", "eprint git is missing\nexit 1\n");

        assert_eq!(
            run(&harness, None, &["doctor"]),
            Err("git is missing".to_string())
        );
    }

    #[test]
    fn a_change_to_the_project_waits_for_a_running_task() {
        let dir = tempfile::tempdir().unwrap();
        let saved_args = dir.path().join("args.txt");
        let script = format!("save-args {}\nprint done\n", saved_args.display());
        let harness = harness_fake::install(dir.path(), "harness", &script);
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let repo = Repo::init(&root).unwrap();
        let mut lock = run_lock::RunLock::hold(&repo).unwrap();
        lock.set_task("task-001").unwrap();
        let folders = folders(&root, &harness);

        let refused = call(&folders, "remove_plugin", &json!({"name": "lint"})).unwrap();
        let catalogs = call(&folders, "remove_catalog", &json!({"name": "mine"})).unwrap();

        assert!(
            matches!(&refused, Err(CallError::Failed(why)) if why.contains("task-001")),
            "{refused:?}"
        );
        assert_eq!(catalogs, Ok("done".to_string()));
        let saved = std::fs::read_to_string(&saved_args).unwrap();
        assert!(saved.contains("marketplace"), "{saved}");
    }

    #[test]
    fn a_command_that_takes_too_long_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let harness = harness_fake::install(dir.path(), "harness", "sleep 30\n");

        let answer = run_within(&harness, None, &["doctor"], Duration::from_millis(300));

        assert!(
            matches!(&answer, Err(why) if why.contains("did not answer")),
            "{answer:?}"
        );
    }
}
