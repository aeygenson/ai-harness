//! How an ACP conversation ended, and the role's outcome made from it.

use harness_core::task::agent::{AgentOutcome, RunEnd};

use super::protocol::AgentError;
use super::Speaker;
use crate::process;

/// The only end of a turn that means the agent finished its work.
const END_TURN: &str = "end_turn";

/// How the conversation ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Turn {
    /// The agent answered the prompt; the protocol's stop reason, such as `end_turn`.
    Ended(String),
    /// The agent would not open a session, usually for lack of a login.
    NoSession(String),
    /// The agent's model answered with nothing (see `protocol::AgentError`);
    /// the agent's error message. The harness may try a fresh session.
    EmptyReply(String),
    /// Something else went wrong before the turn ended; why, for the user.
    Broken(String),
}

/// Turns the finished conversation into the role's outcome. Only `end_turn`
/// is a success; files the agent wrote or tests it ran never make one.
pub(super) fn outcome(
    speaker: Speaker,
    mut log: String,
    finished: &process::Finished,
    turn: Turn,
    notes: &[String],
) -> AgentOutcome {
    process::append_output(&mut log, finished);
    for note in notes {
        log.push_str(note);
        log.push('\n');
    }
    let agent = speaker.kind;
    let (done, message) = match turn {
        Turn::Ended(reason) if reason == END_TURN => (true, String::new()),
        Turn::Ended(reason) => (false, format!("{agent} stopped before the end: {reason}")),
        Turn::NoSession(why) => (
            false,
            // Usually a missing login, but a bad MCP server entry looks the same.
            format!(
                "{agent} did not start working: {why}. If it is about signing in: {}; \
                 otherwise check the role's MCP servers",
                speaker.sign_in
            ),
        ),
        Turn::EmptyReply(why) | Turn::Broken(why) => (false, format!("{agent}: {why}")),
    };
    let end = process::run_end(done, message, &finished.stderr);
    if let RunEnd::Failed(message)
    | RunEnd::TimedOut(message)
    | RunEnd::Disconnected(message)
    | RunEnd::SignInFailed(message) = &end
    {
        log.push_str(message);
        log.push('\n');
    }
    AgentOutcome { end, log }
}

/// The end of a request the agent answered with an error.
pub(super) fn failed_turn(error: AgentError) -> Turn {
    if error.empty_reply {
        Turn::EmptyReply(error.message)
    } else {
        Turn::Broken(error.message)
    }
}
