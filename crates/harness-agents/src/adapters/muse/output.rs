//! Reading what `muse exec --json` printed: one JSON event per line, each
//! `{"payload_type": "...", "payload": {...}}`.

use harness_core::task::agent::{AgentOutcome, RunEnd};

use crate::adapters::antigravity::last_line;
use crate::process::{self, failed};

/// The event that ends a finished run, with the agent's last answer in `text`.
const COMPLETED: &str = "run.terminal.completed";

/// The event with the tokens used and how much of the subscription is left.
const USAGE: &str = "run.usage";

/// The share of the subscription's allowance that means it is used up.
const ALL_USED_PERCENT: f64 = 100.0;

/// What one run printed, as far as the harness needs it.
#[derive(Debug, Default, PartialEq)]
struct Events {
    /// The `text` of the `run.terminal.completed` event, if there was one.
    final_text: Option<String>,
    /// A `run.usage` event said the 5-hour or the weekly allowance is used up.
    allowance_used_up: bool,
}

impl Events {
    /// Reads every line that is an event; other lines are skipped, and so are
    /// events the harness does not need.
    fn read(stdout: &str) -> Self {
        let mut events = Events::default();
        for line in stdout.lines() {
            let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            let payload = &event["payload"];
            match event["payload_type"].as_str() {
                Some(COMPLETED) => {
                    let text = payload["text"].as_str().unwrap_or_default();
                    events.final_text = Some(text.to_string());
                }
                Some(USAGE) => {
                    let allowance = &payload["allowance"];
                    let used_up = ["window", "weekly"].iter().any(|period| {
                        allowance[period]["used_percent"]
                            .as_f64()
                            .is_some_and(|percent| percent >= ALL_USED_PERCENT)
                    });
                    events.allowance_used_up |= used_up;
                }
                _ => {}
            }
        }
        events
    }
}

/// Turns what `muse` printed into the outcome of the role. A run succeeded
/// when `muse` ended with code 0 after a `run.terminal.completed` event.
pub(super) fn outcome(mut log: String, result: Result<process::Finished, String>) -> AgentOutcome {
    let finished = match result {
        Ok(finished) => finished,
        Err(message) => return failed(log, message),
    };
    process::append_output(&mut log, &finished);
    let events = Events::read(&finished.stdout);
    let success = finished.status.success() && events.final_text.is_some();
    let end = if success {
        RunEnd::Succeeded
    } else if events.allowance_used_up {
        RunEnd::UsageLimit
    } else {
        let message = match events.final_text {
            Some(text) if !text.trim().is_empty() => text,
            _ => format!(
                "Muse Code exited ({}) without a result: {}",
                finished.status,
                last_line(&finished.stderr)
            ),
        };
        process::run_end(false, message, &finished.stderr)
    };
    AgentOutcome { end, log }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_final_text_and_a_used_up_allowance_are_read() {
        let stdout = "\
{\"payload_type\":\"run.model.configured\",\"payload\":{\"model_id\":\"muse-spark-1.2\"}}
not json
{\"payload_type\":\"run.usage\",\"payload\":{\"allowance\":{\"window\":{\"used_percent\":100},\"weekly\":{\"used_percent\":40}}}}
{\"payload_type\":\"run.terminal.completed\",\"payload\":{\"terminal\":\"completed\",\"text\":\"done\"}}
";
        let events = Events::read(stdout);
        assert_eq!(events.final_text.as_deref(), Some("done"));
        assert!(events.allowance_used_up);
    }

    #[test]
    fn an_allowance_with_room_left_is_not_used_up() {
        let stdout = "{\"payload_type\":\"run.usage\",\"payload\":{\"allowance\":{\"window\":{\"used_percent\":99.5}}}}\n";
        assert_eq!(Events::read(stdout), Events::default());
    }

    #[test]
    fn a_failure_to_start_is_a_failure_with_its_text() {
        let outcome = outcome(String::new(), Err("cannot start muse".into()));
        assert_eq!(outcome.end, RunEnd::Failed("cannot start muse".into()));
    }
}
