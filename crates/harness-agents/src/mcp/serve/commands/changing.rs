//! The tools that change settings: make the project a harness project, put
//! it on GitHub, add, update or forget a plugin catalog and remove a plugin.
//!
//! What the agent sends goes to `harness` as plain values only: a value
//! that starts with `-` could become an option of its own, so it is refused.

use serde_json::{json, Value};

use super::super::arguments::{
    bool_argument, number_argument, optional_text_argument, text_argument,
};
use super::super::listing::action;
use super::super::tools::CallError;

/// The tool list entries of these tools.
pub(super) fn definitions() -> Vec<Value> {
    let catalog = json!({ "type": "string", "description": "The catalog's name, as list_catalogs shows it." });
    vec![
        action(
            "init_project",
            "Makes the project a harness project, like `harness init`: creates .harness/ with a default harness.toml and commits it. Changes nothing when it is there.",
            &json!({}),
            &[],
        ),
        action(
            "connect_github",
            "Puts the project on GitHub, like `harness github`: makes the repository if it is not there, writes [github] into harness.toml and pushes the main branch. Private unless public is true; ask the person before making anything public.",
            &json!({
                "name": { "type": "string", "description": "The repository, for example vgs-prototype or lisa/vgs-prototype." },
                "public": { "type": "boolean", "description": "Make a new repository public (everyone can see it)." },
            }),
            &["name"],
        ),
        action(
            "add_catalog",
            "Adds a plugin catalog for all projects, like `harness marketplace add`: owner/repo on GitHub, a git address or a local folder.",
            &json!({
                "source": { "type": "string", "description": "Where the catalog is." },
                "name": { "type": "string", "description": "Use this name instead of the one in the catalog." },
            }),
            &["source"],
        ),
        action(
            "update_catalog",
            "Downloads the newest version of one catalog, or of all when name is left out, like `harness marketplace update`.",
            &json!({ "name": catalog }),
            &[],
        ),
        action(
            "remove_catalog",
            "Forgets a catalog, like `harness marketplace remove`; plugins already in projects stay.",
            &json!({ "name": catalog }),
            &["name"],
        ),
        action(
            "eval_plan",
            "Plans an eval of one finished step, like `harness eval plan`: does the role's text (skills, common rules) make its work better? Writes .harness/evals/<id>/plan.toml and commits it; nothing runs yet.",
            &json!({
                "task": { "type": "string", "description": "The task, for example task-012." },
                "step": { "type": "string", "description": "The finished step, for example round-02/03-tester." },
                "conditions": { "type": "string", "description": "From most text to least, for example A,B,C (A all, B only the role's skill, C none), or A,D to check the fact board (D is A without it)." },
                "replicates": { "type": "integer", "description": "Runs per condition, 2 to 10 (default 3)." },
            }),
            &["task", "step"],
        ),
        action(
            "eval_run",
            "Runs an eval's runs that are not done yet, like `harness eval run <id> --mock`, then saves the scores and report.md and commits them. Only check runs here (mock must be true): a pretend agent repeats the step's verdict, the probes run, no judge; free. A call stops after 2 minutes; call it again to go on with the next runs. Real runs take hours and use the person's subscriptions: they start them in the TUI or with `harness eval run <id>` in a terminal. Read the result with eval_show.",
            &json!({
                "eval_id": { "type": "string", "description": "The eval, for example eval-001." },
                "mock": { "type": "boolean", "description": "Must be true: real runs are started in the TUI or a terminal." },
            }),
            &["eval_id", "mock"],
        ),
        action(
            "remove_plugin",
            "Removes a plugin from the project and from every role, like `harness plugin remove`.",
            &json!({
                "name": { "type": "string", "description": "The plugin's name, as harness.toml has it." },
            }),
            &["name"],
        ),
    ]
}

/// The command line words for the tool `name`; `None` when it is not one of these.
pub(super) fn words(name: &str, arguments: &Value) -> Option<Result<Vec<String>, CallError>> {
    let words = match name {
        "init_project" => Ok(vec!["init".to_string()]),
        "connect_github" => github_words(arguments),
        "add_catalog" => add_catalog_words(arguments),
        "update_catalog" => optional_name_words(arguments, &["marketplace", "update"]),
        "remove_catalog" => name_words(arguments, &["marketplace", "remove"]),
        "remove_plugin" => name_words(arguments, &["plugin", "remove"]),
        "eval_plan" => eval_plan_words(arguments),
        "eval_run" => eval_run_words(arguments),
        _ => return None,
    };
    Some(words)
}

/// Whether the tool `name` commits to the project (so it must wait for a run).
/// The catalogs live outside the project, for all projects.
pub(super) fn commits_to_project(name: &str) -> bool {
    matches!(
        name,
        "init_project" | "connect_github" | "remove_plugin" | "eval_plan" | "eval_run"
    )
}

/// `github <name>`, with `--public` when asked.
fn github_words(arguments: &Value) -> Result<Vec<String>, CallError> {
    let mut words = name_words(arguments, &["github"])?;
    if bool_argument(arguments, "public")? {
        words.push("--public".to_string());
    }
    Ok(words)
}

/// `eval plan <task> --step <step>`, with `--conditions` and `--replicates`
/// when given (the command checks their values).
fn eval_plan_words(arguments: &Value) -> Result<Vec<String>, CallError> {
    let task = plain_value("task", text_argument(arguments, "task")?)?;
    let step = plain_value("step", text_argument(arguments, "step")?)?;
    let mut words = vec!["eval".into(), "plan".into(), task, "--step".into(), step];
    if let Some(conditions) = optional_text_argument(arguments, "conditions")? {
        words.extend([
            "--conditions".into(),
            plain_value("conditions", conditions)?,
        ]);
    }
    if let Some(replicates) = number_argument(arguments, "replicates")? {
        words.extend(["--replicates".into(), replicates.to_string()]);
    }
    Ok(words)
}

/// `eval run <id> --mock`; runs with real agents are refused for now.
fn eval_run_words(arguments: &Value) -> Result<Vec<String>, CallError> {
    let id = plain_value("eval_id", text_argument(arguments, "eval_id")?)?;
    if !bool_argument(arguments, "mock")? {
        return Err(CallError::BadArguments(
            "mock must be true: real runs take hours and use the person's subscriptions; \
             they start them in the TUI or with `harness eval run <id>` in a terminal"
                .into(),
        ));
    }
    Ok(vec!["eval".into(), "run".into(), id, "--mock".into()])
}

/// `marketplace add <source>`, with `--name` when given.
fn add_catalog_words(arguments: &Value) -> Result<Vec<String>, CallError> {
    let source = plain_value("source", text_argument(arguments, "source")?)?;
    let mut words = vec!["marketplace".to_string(), "add".to_string(), source];
    if let Some(name) = optional_text_argument(arguments, "name")? {
        words.extend(["--name".to_string(), plain_value("name", name)?]);
    }
    Ok(words)
}

/// `command` followed by the `name` argument, which the tool needs.
fn name_words(arguments: &Value, command: &[&str]) -> Result<Vec<String>, CallError> {
    let name = plain_value("name", text_argument(arguments, "name")?)?;
    Ok(with(command, Some(name)))
}

/// `command`, followed by the `name` argument when it is given.
fn optional_name_words(arguments: &Value, command: &[&str]) -> Result<Vec<String>, CallError> {
    let name = optional_text_argument(arguments, "name")?
        .map(|name| plain_value("name", name))
        .transpose()?;
    Ok(with(command, name))
}

/// The words of `command`, then `value` if there is one.
fn with(command: &[&str], value: Option<String>) -> Vec<String> {
    let mut words: Vec<String> = command.iter().map(|w| (*w).to_string()).collect();
    words.extend(value);
    words
}

/// `value` when it can only be read as a value: not empty, not starting
/// with `-` (that would make it an option) and without control characters.
/// Spaces around it are refused too: the command trims them, and the value
/// could then start with `-` after all.
fn plain_value(argument: &str, value: &str) -> Result<String, CallError> {
    if value.is_empty()
        || value.trim() != value
        || value.starts_with('-')
        || value.chars().any(char::is_control)
    {
        return Err(CallError::BadArguments(format!(
            "{argument} {value:?}: give a plain value, not empty and not starting with -"
        )));
    }
    Ok(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words_of(name: &str, arguments: &Value) -> Result<Vec<String>, CallError> {
        words(name, arguments).unwrap()
    }

    #[test]
    fn each_tool_gives_its_command() {
        let cases = [
            ("init_project", json!({}), vec!["init"]),
            (
                "connect_github",
                json!({"name": "lisa/app"}),
                vec!["github", "lisa/app"],
            ),
            (
                "connect_github",
                json!({"name": "app", "public": true}),
                vec!["github", "app", "--public"],
            ),
            (
                "add_catalog",
                json!({"source": "owner/repo"}),
                vec!["marketplace", "add", "owner/repo"],
            ),
            (
                "add_catalog",
                json!({"source": "/tmp/cat", "name": "mine"}),
                vec!["marketplace", "add", "/tmp/cat", "--name", "mine"],
            ),
            ("update_catalog", json!({}), vec!["marketplace", "update"]),
            (
                "update_catalog",
                json!({"name": "mine"}),
                vec!["marketplace", "update", "mine"],
            ),
            (
                "remove_catalog",
                json!({"name": "mine"}),
                vec!["marketplace", "remove", "mine"],
            ),
            (
                "remove_plugin",
                json!({"name": "lint"}),
                vec!["plugin", "remove", "lint"],
            ),
            (
                "eval_plan",
                json!({"task": "task-012", "step": "round-02/03-tester", "conditions": "A,C", "replicates": 5}),
                vec![
                    "eval",
                    "plan",
                    "task-012",
                    "--step",
                    "round-02/03-tester",
                    "--conditions",
                    "A,C",
                    "--replicates",
                    "5",
                ],
            ),
            (
                "eval_run",
                json!({"eval_id": "eval-001", "mock": true}),
                vec!["eval", "run", "eval-001", "--mock"],
            ),
        ];
        for (name, arguments, expected) in cases {
            assert_eq!(
                words_of(name, &arguments),
                Ok(expected.iter().map(|w| (*w).to_string()).collect()),
                "{name}"
            );
        }
    }

    #[test]
    fn values_that_could_become_options_are_refused() {
        for (name, arguments) in [
            ("connect_github", json!({"name": "--public"})),
            ("connect_github", json!({})),
            ("connect_github", json!({"name": "app", "public": "yes"})),
            ("add_catalog", json!({"source": "-C/etc"})),
            ("add_catalog", json!({"source": "ok", "name": "--help"})),
            ("update_catalog", json!({"name": "-x"})),
            ("remove_catalog", json!({"name": " "})),
            ("add_catalog", json!({"source": " -fx.git"})),
            ("remove_plugin", json!({"name": "lint "})),
            ("remove_plugin", json!({"name": "a\nb"})),
            ("eval_plan", json!({"task": "task-1", "step": "--help"})),
            (
                "eval_plan",
                json!({"task": "task-1", "step": "s", "replicates": -1}),
            ),
            ("eval_run", json!({"eval_id": "eval-001"})),
            ("eval_run", json!({"eval_id": "eval-001", "mock": false})),
            ("eval_run", json!({"eval_id": "-h", "mock": true})),
        ] {
            let answer = words_of(name, &arguments);
            assert!(
                matches!(answer, Err(CallError::BadArguments(_))),
                "{name}: {answer:?}"
            );
        }
    }

    #[test]
    fn only_the_tools_that_commit_to_the_project_wait_for_a_run() {
        let tools = definitions();
        let waiting: Vec<&str> = tools
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .filter(|name| commits_to_project(name))
            .collect();
        assert_eq!(
            waiting,
            [
                "init_project",
                "connect_github",
                "eval_plan",
                "eval_run",
                "remove_plugin"
            ]
        );
    }

    #[test]
    fn another_tool_is_not_one_of_these() {
        assert!(words("list_secrets", &json!({})).is_none());
    }
}
