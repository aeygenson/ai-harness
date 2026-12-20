//! What the harness does when an agent's model answers with nothing.
//!
//! Seen live with `OpenCode` 2.6.6 and a small local model: after
//! a tool result the model gave an empty reply, `OpenCode` asked it twice
//! itself to go on in the same session, got nothing again and answered the
//! harness's `session/prompt` with the error `Response remained empty after
//! two continuations` (see `protocol::AgentError`). A third request in that
//! session has little chance, so the harness calls the old session off
//! (`session/cancel`) and opens one fresh session in the same agent process,
//! with the role's prompt and a note that the project already holds the
//! earlier work.
//!
//! Only the error itself was seen live; that `OpenCode` then takes the cancel
//! and a second session in the same process is what the protocol promises,
//! not yet seen with a real model.
//!
//! This never makes the role succeed by itself: only `end_turn` counts as
//! done, and the harness core still checks the role's result. The harness
//! sends a prompt again, never a tool call, so nothing the agent already did
//! is done again by the harness; the note asks the agent not to repeat it.

use serde_json::{json, Value};

use super::permission::{self, Refused};

/// How many fresh sessions the harness opens after an empty reply. One: the
/// same model in the same project tends to stall at the same place, and the
/// fresh session must make do with what is left of the role's time limit.
pub(super) const MAX_FRESH_SESSIONS: u32 = 1;

/// The prompt of the fresh session: the role's own prompt, then what
/// happened and what not to repeat, then what was `refused` in the last
/// prompt, which the new session would otherwise ask for again.
pub(super) fn fresh_session_prompt(prompt: &str, refused: &[Refused]) -> String {
    let mut text = format!(
        "{prompt}\n\n\
         Note from the harness: an earlier session of yours for this same step ended \
         early because the model's reply was empty. What that session changed in the \
         project is still there. Look at the project first: keep what is already done, \
         do not do finished work again and do not run again a command whose result is \
         already there. Then finish the step as the instructions above say, including \
         the files they ask you to write."
    );
    if !refused.is_empty() {
        text.push_str("\n\n");
        text.push_str(&permission::go_on_prompt(refused));
    }
    text
}

/// The note in the log when the harness opens a fresh session.
pub(super) fn fresh_session_note(done: u32) -> String {
    format!(
        "harness opened a fresh session after the agent's empty reply ({done} of {MAX_FRESH_SESSIONS})"
    )
}

/// Why the role failed when the reply stayed empty in the fresh session too.
pub(super) fn gave_up_on_empty_reply(why: &str) -> String {
    format!(
        "its model gave an empty reply ({why}), also in the fresh session the harness \
         opened for it. This comes from the model, not from the role's work: a small \
         local model can stop answering after a tool result. Check how the agent's \
         settings serve the model (its chat template, its limits), or give the role \
         another agent"
    )
}

/// Why the role failed when the fresh session could not even be opened.
pub(super) fn no_fresh_session(why: &str, failed: &str) -> String {
    format!(
        "its model gave an empty reply ({why}), and the fresh session the harness \
         tried to open failed: {failed}"
    )
}

/// Whether a request of the agent belongs to a session the harness already
/// called off. A request without a session id counts as the current one.
pub(super) fn from_ended_session(params: &Value, ended: &[String]) -> bool {
    params
        .get("sessionId")
        .and_then(Value::as_str)
        .is_some_and(|session| ended.iter().any(|old| old == session))
}

/// The answer to a permission request of a called-off session: the harness
/// allows nothing there, whatever the role may do. A tool the agent's own
/// settings allow without asking is out of the harness's reach, as always.
pub(super) fn called_off() -> Value {
    json!({ "outcome": { "outcome": "cancelled" } })
}

/// The note in the log for such a request.
pub(super) const ENDED_SESSION_NOTE: &str =
    "harness called off a permission request of a session it had already ended";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fresh_prompt_keeps_the_role_prompt_and_says_not_to_repeat_work() {
        let text = fresh_session_prompt("Design a parser", &[]);

        assert!(text.starts_with("Design a parser\n\n"), "{text}");
        assert!(text.contains("do not do finished work again"), "{text}");
        // The prompt above names the files; the note does not, so it also
        // fits the retrospective and the eval judge, which write others.
        assert!(!text.contains("handoff.json"), "{text}");
    }

    #[test]
    fn only_requests_of_an_ended_session_are_called_off() {
        let ended = vec!["s1".to_string()];

        assert!(from_ended_session(&json!({ "sessionId": "s1" }), &ended));
        assert!(!from_ended_session(&json!({ "sessionId": "s2" }), &ended));
        assert!(!from_ended_session(&json!({}), &ended));
        assert!(!from_ended_session(&json!({ "sessionId": "s1" }), &[]));
    }
}
