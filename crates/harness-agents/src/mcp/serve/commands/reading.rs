//! The tools that only read: the saved secrets' names, the plugin catalogs
//! and their plugins, a retrospective, the agents' models, the agents and
//! the computer check.

use serde_json::{json, Value};

use super::super::arguments::optional_text_argument;
use super::super::listing::tool;
use super::super::tools::CallError;

/// The tool list entries of these tools.
pub(super) fn definitions() -> Vec<Value> {
    vec![
        tool(
            "list_secrets",
            "The names of the saved secrets for MCP servers, like `harness secret list`; never their values.",
            &json!({}),
            &[],
        ),
        tool(
            "list_catalogs",
            "The plugin catalogs added on this computer, like `harness marketplace list`.",
            &json!({}),
            &[],
        ),
        tool(
            "list_plugins",
            "The plugins of all added catalogs, like `harness plugin list`.",
            &json!({
                "agent": { "type": "string", "enum": ["claude", "codex"], "description": "Only plugins for this agent." },
            }),
            &[],
        ),
        tool(
            "read_retro",
            "One retrospective's notes and proposals with the changes they make, like `harness retro show`.",
            &json!({
                "number": { "type": "string", "description": "The retrospective's number, for example 004." },
            }),
            &["number"],
        ),
        tool(
            "list_models",
            "The models and effort levels each agent offers, as last asked, like `harness models`.",
            &json!({}),
            &[],
        ),
        tool(
            "list_agents",
            "Which agents are installed on this computer, their versions and logins, like `harness agents`.",
            &json!({}),
            &[],
        ),
        tool(
            "eval_show",
            "An eval's runs, scores and what the rule says, like `harness eval show`; without eval_id, the list of evals.",
            &json!({
                "eval_id": { "type": "string", "description": "The eval, for example eval-001." },
            }),
            &[],
        ),
        tool(
            "doctor",
            "Checks that the programs and agents the harness needs are here, like `harness doctor`, with what to do about anything missing.",
            &json!({}),
            &[],
        ),
    ]
}

/// The command line words for the tool `name`; `None` when it is not one of these.
pub(super) fn words(name: &str, arguments: &Value) -> Option<Result<Vec<String>, CallError>> {
    let fixed: &[&str] = match name {
        "list_secrets" => &["secret", "list"],
        "list_catalogs" => &["marketplace", "list"],
        "list_models" => &["models"],
        "list_agents" => &["agents"],
        "doctor" => &["doctor"],
        "list_plugins" => return Some(plugin_words(arguments)),
        "read_retro" => return Some(retro_words(arguments)),
        "eval_show" => return Some(eval_words(arguments)),
        _ => return None,
    };
    Some(Ok(fixed.iter().map(|w| (*w).to_string()).collect()))
}

/// `plugin list`, with `--agent` when the agent asked for one.
fn plugin_words(arguments: &Value) -> Result<Vec<String>, CallError> {
    let mut words = vec!["plugin".to_string(), "list".to_string()];
    match optional_text_argument(arguments, "agent")? {
        None => {}
        // Checked here, so nothing an agent sends becomes an option of its own.
        Some(agent @ ("claude" | "codex")) => words.extend(["--agent".to_string(), agent.into()]),
        Some(other) => {
            return Err(CallError::BadArguments(format!(
                "agent {other:?}: plugins are for claude or codex"
            )))
        }
    }
    Ok(words)
}

/// `retro show <number>`; the number must be digits only.
fn retro_words(arguments: &Value) -> Result<Vec<String>, CallError> {
    let number = optional_text_argument(arguments, "number")?.unwrap_or_default();
    if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
        return Err(CallError::BadArguments(format!(
            "number {number:?}: a retrospective's number is digits, for example 004"
        )));
    }
    Ok(vec!["retro".into(), "show".into(), number.to_string()])
}

/// `eval show`, with the eval's id when given; it must look like `eval-001`.
fn eval_words(arguments: &Value) -> Result<Vec<String>, CallError> {
    let mut words = vec!["eval".to_string(), "show".to_string()];
    if let Some(id) = optional_text_argument(arguments, "eval_id")? {
        let digits = id.strip_prefix("eval-").unwrap_or_default();
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return Err(CallError::BadArguments(format!(
                "eval_id {id:?}: an eval is named like eval-001"
            )));
        }
        words.push(id.to_string());
    }
    Ok(words)
}
