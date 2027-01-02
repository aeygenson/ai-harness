//! Runs a role with an agent that speaks the Agent Client Protocol (ACP):
//! Gemini CLI (`gemini --acp`), or any other agent whose command the user
//! gives (`[acp]` in `harness.toml`).
//!
//! The harness is the protocol's "client": it starts the agent, says hello
//! (`initialize`), opens a session in the project folder with the role's
//! MCP servers (`session/new`), sends the prompt (`session/prompt`) and reads
//! until the turn ends. While the agent works it may ask whether it may run
//! a tool (`session/request_permission`); the answer follows the role's
//! rights (see [`permission`]). The harness offers no file or terminal
//! methods: the agent uses its own tools.
//!
//! Some agents (such as `opencode acp`) end the whole turn with `cancelled` when a tool
//! is refused, instead of going on without it. The harness then tells the
//! agent, in a new prompt in the same session, what was refused and that the
//! refusal is final, at most `chat::MAX_GO_ON` times; see `chat::Chat::prompt_until_done`.
//!
//! An agent may also answer a prompt with an error because its model gave
//! an empty reply (`OpenCode`: `Response remained empty after two
//! continuations`). The harness then opens one fresh session; see
//! [`follow_up`]. Success is still only `end_turn`.
//!
//! The protocol has no way to force an agent to ask first, so, as with
//! every agent, the git check after the role is what decides which changed
//! files stand, and the tripwire watches what git cannot see.

mod chat;
mod follow_up;
mod generic;
mod outcome;
mod permission;
mod protocol;

use std::process::Command;

use harness_core::config::AgentKind;
use harness_core::secret;
use harness_core::task::agent::{AgentOutcome, RoleJob, RunEnd};

use crate::process::{self, failed};
use crate::role_settings::RoleSettings;
use chat::talk;
pub use generic::Acp;
use outcome::outcome;
use permission::Place;

/// What [`run_role`] needs besides the job: which agent it is (for the log
/// and the messages) and how to sign in when the agent says it is not.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Speaker<'a> {
    /// The agent, as `harness.toml` names it.
    pub kind: AgentKind,
    /// What to do when the agent refuses for lack of a login.
    pub sign_in: &'a str,
}

/// Runs `command` (the agent, ready to speak ACP on its standard input and
/// output) for `job`, and turns the conversation into the role's outcome.
pub(crate) async fn run_role(
    speaker: Speaker<'_>,
    command: Command,
    job: &RoleJob,
    settings: &RoleSettings,
) -> AgentOutcome {
    let log = settings.header(speaker.kind, job);
    let secrets = settings.server_secrets(job.role);
    let place = Place {
        role: job.role,
        project_dir: &job.project_dir,
        output_dir: &job.output_dir,
    };
    let servers = settings.servers(job.role);
    let talked = process::run_talking(
        command,
        settings.timeout(),
        &secrets,
        &job.stop,
        |stdin, lines| talk(stdin, lines, place, servers, &job.prompt),
    )
    .await;
    let (finished, found) = match talked {
        Ok((finished, found)) => (Ok(finished), Some(found)),
        Err(message) => (Err(message), None),
    };
    // What the agent printed becomes `agent.log`, which is committed: an MCP
    // tool may echo a key back, so the role's secrets are hidden first.
    let finished = match process::hide_secrets(finished, secrets.iter().copied()) {
        Ok(finished) => finished,
        Err(message) => return failed(log, message),
    };
    let Some((turn, notes)) = found else {
        return failed(log, "the agent ended without a conversation".into());
    };
    let mut result = outcome(speaker, log, &finished, turn, &notes);
    // The notes (a refused tool's title) and the agent's error text come from
    // the agent too, so they get the same hiding.
    result.log = secret::hide(&result.log, &secrets);
    if let RunEnd::Failed(message)
    | RunEnd::TimedOut(message)
    | RunEnd::Disconnected(message)
    | RunEnd::SignInFailed(message) = &mut result.end
    {
        *message = secret::hide(message, &secrets);
    }
    result
}

#[cfg(test)]
mod tests;
