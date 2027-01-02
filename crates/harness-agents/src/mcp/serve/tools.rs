//! The server's tools: their descriptions for `tools/list` and the call of one.
//!
//! The reading tools say so (`readOnlyHint`), so an agent may call them
//! without asking; the tools that act (see `actions`) do not.

use std::fmt;
use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use super::arguments::{
    bool_argument, count_argument, number_argument, optional_text_argument, text_argument,
};
use super::decisions::{self, Decide, Seen};
use super::listing::{action, tool};
use super::{actions, commands, drill, note, read};

/// How long `wait_for_change` waits when the agent does not say.
const DEFAULT_WAIT_SECONDS: u64 = 60;

/// The longest `wait_for_change` may wait: agents give up on a tool call after
/// a few minutes, and the agent can simply call it again.
const MAX_WAIT_SECONDS: u64 = 600;

/// Why a tool call got no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CallError {
    /// The agent asked for a tool the server does not have.
    UnknownTool(String),
    /// An argument is missing or has the wrong type.
    BadArguments(String),
    /// The tool ran but could not read what it needed (a missing task, a broken file).
    Failed(String),
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CallError::UnknownTool(name) => write!(f, "there is no tool {name:?}"),
            CallError::BadArguments(why) | CallError::Failed(why) => f.write_str(why),
        }
    }
}

/// Where the tools read from and work in.
#[derive(Debug, Clone)]
pub(super) struct Folders<'a> {
    /// The project folder (a git repository).
    pub(super) root: &'a Path,
    /// The `harness` program `start_run` starts.
    pub(super) harness: &'a Path,
    /// The project's `.harness` folder (with `harness.toml`).
    pub(super) harness_dir: &'a Path,
}

/// The tool list for `tools/list`.
pub(super) fn definitions() -> Value {
    let task = json!({ "type": "string", "description": "The task id, for example task-001." });
    let mut tools = json!([
        tool(
            "list_tasks",
            "Every task of the project: id, title, stage (who works or why it waits), round and round limit. \
             saved_copy: true means the task was finished on a branch not checked out now; it can be read, \
             but decisions and runs need its branch checked out.",
            &json!({}),
            &[],
        ),
        tool(
            "task_status",
            "One task in detail: description, stage, every step so far (numbered) and failed attempts.",
            &json!({ "task": task }),
            &["task"],
        ),
        tool(
            "read_step",
            "One step of a task in full: the role's handoff, its notes and the end of its agent.log.",
            &json!({
                "task": task,
                "step": { "type": "integer", "minimum": 1, "description": "The step number from task_status." },
            }),
            &["task", "step"],
        ),
        tool(
            "retro_stats",
            "Retrospective statistics (rounds, returns, repeated issues, skills, tokens) of one task or of all tasks, as Markdown.",
            &json!({ "task": { "type": "string", "description": "A task id; leave out for all tasks." } }),
            &[],
        ),
        tool(
            "read_settings",
            "The project's harness.toml: roles, agents, models, skills, MCP servers and [acp] (the command of an `acp` agent, with each role's own profile in [acp.roles.*]). It holds no secret values.",
            &json!({}),
            &[],
        ),
        tool(
            "wait_for_change",
            "Waits until the task's state changes (a role finished, it waits for a decision, it is done) or the time runs out. Returns the new stage and whether it changed.",
            &json!({
                "task": task,
                "seconds": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_WAIT_SECONDS,
                    "description": format!("How long to wait; {DEFAULT_WAIT_SECONDS} if left out."),
                },
            }),
            &["task"],
        ),
        tool(
            "drill",
            "A fire drill of the harness's brakes, like `harness drill` (a few seconds): a pretend agent misbehaves in a temporary folder (forbidden and protected files, git commit, git settings and hooks, round limit, time limit, Stop now) and each brake must stop it. One line per brake, ✓ or ✗ with the reason. Changes no project and uses no subscription.",
            &json!({}),
            &[],
        ),
        tool(
            "read_run_log",
            "The end of what the harness printed in the last run started with start_run: why it stopped and what comes next.",
            &json!({ "task": task }),
            &["task"],
        ),
    ]);
    tools
        .as_array_mut()
        .expect("the list above is an array")
        .extend(action_definitions(&task));
    tools
        .as_array_mut()
        .expect("the list above is an array")
        .extend(commands::definitions());
    tools
}

/// The tools that change something, for [`definitions`].
fn action_definitions(task: &Value) -> Vec<Value> {
    let seen_steps = json!({
        "type": "integer",
        "minimum": 0,
        "description": "How many steps task_status showed: refused if the task has moved on since.",
    });
    let seen_stage = json!({
        "type": "string",
        "description": "The stage task_status showed, as written there: refused if it has changed since.",
    });
    vec![
        action(
            "create_task",
            "Creates a task and commits it, like `harness task new`. Refused when an unfinished task has the same text (unless allow_duplicate) or another harness works in the project.",
            &json!({
                "description": { "type": "string", "description": "What the task should do; the first line is its title." },
                "task": { "type": "string", "description": "The id, for example task-012; the next free one if left out." },
                "allow_duplicate": { "type": "boolean", "description": "Create it even if an unfinished task has the same text." },
            }),
            &["description"],
        ),
        action(
            "start_run",
            "Starts the task's roles in the background, like `harness run`, and answers within a few seconds. It runs until the task is done or needs a person; a stopped task continues, a done one is sent to GitHub again. On a Linux desktop it runs in a systemd scope of its own (closing the terminal does not stop it) and keeps the computer from sleeping while it runs.",
            &json!({ "task": task }),
            &["task"],
        ),
        action(
            "stop_run",
            "Asks the harness running the task (here, in the TUI or a terminal) to stop once the running role has finished, or at once with now.",
            &json!({
                "task": task,
                "now": { "type": "boolean", "description": "Stop the running agent at once; its unfinished work is kept." },
            }),
            &["task"],
        ),
        action(
            "decide",
            "The user's decision on a task waiting for them: approve the architect's design (or send it back with to=architect), answer a role's question, send work back, or give a task at its round limit 5 more rounds. At \"waiting: approve changes to CI\" (task_status lists them in ci_files_to_approve: commands that run on a server, often with secrets) show the user the change first: leaving `to` out approves it, to=developer has it taken back; if it asks for `to`, finish_task approves it. Saved like `harness approve`, marked as sent through MCP; then call start_run. Without `to`: the developer after a design, the role a question suggests in answer_to, the stopped role; elsewhere `to` is needed.",
            &json!({
                "task": task,
                "seen_steps": seen_steps,
                "seen_stage": seen_stage,
                "to": { "type": "string", "description": "The role that continues: architect, developer, tester or security." },
                "notes": { "type": "string", "description": "What that role should know or do; the first line is the summary." },
            }),
            &["task", "seen_steps", "seen_stage", "notes"],
        ),
        action(
            "rethink",
            "Asks the architect to stop patching and propose a different approach, for a task waiting for the user that keeps going round in circles. The harness also does this by itself when one role sends the work back 3 times in a row; the task then waits as \"approve a new approach\": accept it with decide to=architect (the architect rewrites the design, the user approves it as usual), go on the old way with decide to=<another role>, or call rethink again for another proposal. Saved like `harness rethink`; then call start_run.",
            &json!({
                "task": task,
                "seen_steps": seen_steps,
                "seen_stage": seen_stage,
                "notes": { "type": "string", "description": "What the architect should know, for example what the user thinks keeps going wrong; may be empty." },
            }),
            &["task", "seen_steps", "seen_stage", "notes"],
        ),
        action(
            "note_for_role",
            "Leaves the user's note for the role a task is with (stage \"working: <role>\"), for example when it failed twice because of a wrong earlier note; that role reads it in its next run, until its step is accepted. Like `harness note`; a newer note replaces the older one. A task waiting for the user takes notes with decide instead. Only with the user's own correction; then call start_run.",
            &json!({
                "task": task,
                "seen_steps": seen_steps,
                "seen_stage": seen_stage,
                "note": { "type": "string", "description": "What the role should know, for example a correction of an earlier note." },
            }),
            &["task", "seen_steps", "seen_stage", "note"],
        ),
        action(
            "finish_task",
            "Accepts the result and finishes the task whenever it waits for the user (usually after the architect's final review handed it over). Only with the user's own words of acceptance, as they wrote them; they are saved in the history.",
            &json!({
                "task": task,
                "seen_steps": seen_steps,
                "seen_stage": seen_stage,
                "user_words": { "type": "string", "description": "The user's own message accepting the result, word for word." },
            }),
            &["task", "seen_steps", "seen_stage", "user_words"],
        ),
    ]
}

/// Runs the tool `name` with `arguments` and returns its text.
pub(super) fn call(
    folders: &Folders<'_>,
    poll: Duration,
    name: &str,
    arguments: &Value,
) -> Result<String, CallError> {
    if let Some(result) = commands::call(folders, name, arguments) {
        return result;
    }
    // Each task is read where it lives: the project folder or its own folder.
    let place_of = |task: &str| read::task_place(folders.root, task).map_err(CallError::Failed);
    let runs_of = |task: &str| place_of(task).map(|place| place.runs_dir());
    let value = match name {
        "list_tasks" => read::list_tasks(folders.root),
        "task_status" => {
            let task = text_argument(arguments, "task")?;
            read::task_status(&place_of(task)?)
        }
        "read_step" => {
            let step = number_argument(arguments, "step")?.unwrap_or(0);
            let step = usize::try_from(step)
                .map_err(|_too_big| CallError::BadArguments(format!("step {step} is too big")))?;
            let task = text_argument(arguments, "task")?;
            read::read_step(&runs_of(task)?, task, step)
        }
        "retro_stats" => {
            let task = optional_text_argument(arguments, "task")?;
            return read::retro_stats(folders.root, folders.harness_dir, task)
                .map_err(CallError::Failed);
        }
        "read_settings" => {
            return read::read_settings(folders.harness_dir).map_err(CallError::Failed);
        }
        "create_task" => {
            let description = text_argument(arguments, "description")?;
            let task = optional_text_argument(arguments, "task")?;
            let duplicate = bool_argument(arguments, "allow_duplicate")?;
            return actions::create_task(folders.root, task, description, duplicate)
                .map_err(CallError::Failed);
        }
        "start_run" => {
            let task = text_argument(arguments, "task")?;
            return actions::start_run(folders.root, folders.harness, task)
                .map_err(CallError::Failed);
        }
        "stop_run" => {
            let now = bool_argument(arguments, "now")?;
            return actions::stop_run(folders.root, text_argument(arguments, "task")?, now)
                .map_err(CallError::Failed);
        }
        "decide" => {
            let ask = Decide {
                task: text_argument(arguments, "task")?,
                seen: seen_argument(arguments)?,
                to: optional_text_argument(arguments, "to")?,
                notes: text_argument(arguments, "notes")?,
            };
            return decisions::decide(folders.root, ask).map_err(CallError::Failed);
        }
        "rethink" => {
            let task = text_argument(arguments, "task")?;
            let seen = seen_argument(arguments)?;
            let notes = optional_text_argument(arguments, "notes")?.unwrap_or_default();
            return decisions::rethink(folders.root, task, seen, notes).map_err(CallError::Failed);
        }
        "note_for_role" => {
            let task = text_argument(arguments, "task")?;
            let seen = seen_argument(arguments)?;
            let words = text_argument(arguments, "note")?;
            return note::note_for_role(folders.root, task, seen, words).map_err(CallError::Failed);
        }
        "finish_task" => {
            let task = text_argument(arguments, "task")?;
            let seen = seen_argument(arguments)?;
            let words = text_argument(arguments, "user_words")?;
            return decisions::finish_task(folders.root, task, seen, words)
                .map_err(CallError::Failed);
        }
        "read_run_log" => {
            return actions::read_run_log(folders.root, text_argument(arguments, "task")?)
                .map_err(CallError::Failed);
        }
        "drill" => return drill::drill(folders.harness).map_err(CallError::Failed),
        "wait_for_change" => {
            let seconds = number_argument(arguments, "seconds")?
                .unwrap_or(DEFAULT_WAIT_SECONDS)
                .clamp(1, MAX_WAIT_SECONDS);
            let task = text_argument(arguments, "task")?;
            read::wait_for_change(&runs_of(task)?, task, Duration::from_secs(seconds), poll)
        }
        _ => return Err(CallError::UnknownTool(name.to_string())),
    };
    let value = value.map_err(CallError::Failed)?;
    serde_json::to_string_pretty(&value).map_err(|e| CallError::Failed(e.to_string()))
}

/// The `seen_steps` and `seen_stage` arguments of a decision.
fn seen_argument(arguments: &Value) -> Result<Seen<'_>, CallError> {
    Ok(Seen {
        steps: count_argument(arguments, "seen_steps")?,
        stage: text_argument(arguments, "seen_stage")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_reading_tools_say_they_only_read() {
        let tools = definitions();
        let acting: Vec<&str> = tools
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["annotations"]["readOnlyHint"] == false)
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            acting,
            [
                "create_task",
                "start_run",
                "stop_run",
                "decide",
                "rethink",
                "note_for_role",
                "finish_task",
                "init_project",
                "connect_github",
                "add_catalog",
                "update_catalog",
                "remove_catalog",
                "eval_plan",
                "eval_run",
                "remove_plugin"
            ]
        );
        assert_eq!(tools.as_array().unwrap().len(), 31);
    }
}
