//! The harness's side of one ACP conversation: hello, a session, the prompt,
//! the agent's own requests on the way, and the follow-ups after a refusal
//! (see [`MAX_GO_ON`]) or an empty reply (see [`follow_up`]).

use harness_core::mcp::McpServer;
use serde_json::Value;

use super::follow_up;
use super::outcome::{failed_turn, Turn};
use super::permission::{self, Place, Refused};
use super::protocol::{self, Message, INITIALIZE_ID, NEW_SESSION_ID, PROTOCOL_VERSION};
use crate::process::{AgentLines, AgentStdin};

/// The end of a turn that was called off. The harness sends `session/cancel`
/// only to a session it gives up after an empty reply (the user's stop ends
/// the whole agent instead), so this comes from the agent, or from a
/// permission answer called off for lack of a fitting option (see
/// [`permission::answer`]).
const CANCELLED: &str = "cancelled";

/// How many times the harness asks an agent that called its turn off after a
/// refusal to go on without the refused tool. Two is enough for an agent that
/// listens; one that asks for the same thing again would only loop.
pub(super) const MAX_GO_ON: u64 = 2;

/// Holds the whole conversation and gives the agent's output back with how
/// the turn ended and the harness's notes (the tools it refused).
pub(super) async fn talk<'s>(
    mut stdin: AgentStdin,
    mut lines: AgentLines<'s>,
    place: Place<'_>,
    servers: &[McpServer],
    prompt: &str,
) -> (AgentLines<'s>, (Turn, Vec<String>)) {
    let mut notes = Vec::new();
    let mut chat = Chat {
        stdin: &mut stdin,
        lines: &mut lines,
        place,
        notes: &mut notes,
        refused: Vec::new(),
        next_id: NEW_SESSION_ID,
        ended_sessions: Vec::new(),
    };
    let turn = chat.whole(servers, prompt).await;
    (lines, (turn, notes))
}

/// The harness's side of one conversation.
struct Chat<'c, 's, 'p> {
    stdin: &'c mut AgentStdin,
    lines: &'c mut AgentLines<'s>,
    place: Place<'p>,
    notes: &'c mut Vec<String>,
    /// What the harness refused during the current prompt.
    refused: Vec<Refused>,
    /// The id of the harness's next request after `initialize`: each
    /// session and each prompt takes a new one, so answers never mix up.
    next_id: u64,
    /// The sessions the harness called off after an empty reply.
    ended_sessions: Vec<String>,
}

impl Chat<'_, '_, '_> {
    /// Hello, a new session, the prompt; ends with the stop reason. After an
    /// empty reply, one fresh session with the role's prompt and a note.
    async fn whole(&mut self, servers: &[McpServer], prompt: &str) -> Turn {
        let hello = match self.ask(INITIALIZE_ID, &protocol::initialize()).await {
            Ok(hello) => hello,
            Err(turn) => return turn,
        };
        let version = hello.get("protocolVersion").and_then(Value::as_u64);
        if version != Some(PROTOCOL_VERSION) {
            return Turn::Broken(format!(
                "the agent speaks ACP version {}, the harness only version {PROTOCOL_VERSION}",
                version.map_or_else(|| "?".to_string(), |v| v.to_string())
            ));
        }
        let mut text = prompt.to_string();
        let mut fresh = 0;
        // The empty reply that made the harness open the current session.
        let mut empty: Option<String> = None;
        loop {
            let session_id = match (self.open_session(servers).await, &empty) {
                (Ok(session_id), _) => session_id,
                // The agent did work before, so this is no login problem;
                // the empty reply stays the reason the user reads.
                (Err(Turn::NoSession(failed) | Turn::Broken(failed)), Some(why)) => {
                    return Turn::Broken(follow_up::no_fresh_session(why, &failed));
                }
                (Err(turn), _) => return turn,
            };
            let why = match self.prompt_until_done(&session_id, &text).await {
                Turn::EmptyReply(why) => why,
                // Every other end, success included, is final.
                turn @ (Turn::Ended(_) | Turn::NoSession(_) | Turn::Broken(_)) => return turn,
            };
            if fresh == follow_up::MAX_FRESH_SESSIONS {
                return Turn::Broken(follow_up::gave_up_on_empty_reply(&why));
            }
            // The old session should be idle; the cancel asks the agent to
            // stop anything still running there, and its permission requests
            // from now on are called off (see `reply`). An agent that is
            // already gone cannot take it: then the empty reply is the reason.
            if self.send(&protocol::cancel(&session_id)).await.is_err() {
                return Turn::EmptyReply(why);
            }
            self.ended_sessions.push(session_id);
            fresh += 1;
            self.notes.push(follow_up::fresh_session_note(fresh));
            // What was refused in the last prompt stays refused in the new session.
            text = follow_up::fresh_session_prompt(prompt, &self.refused);
            empty = Some(why);
        }
    }

    /// Opens a session in the project folder; gives back its id.
    async fn open_session(&mut self, servers: &[McpServer]) -> Result<String, Turn> {
        let id = self.take_id();
        let new_session = protocol::new_session(id, self.place.project_dir, servers);
        let session = match self.ask(id, &new_session).await {
            Ok(session) => session,
            Err(Turn::Broken(why)) => return Err(Turn::NoSession(why)),
            Err(turn) => return Err(turn),
        };
        match session.get("sessionId").and_then(Value::as_str) {
            Some(session_id) => Ok(session_id.to_string()),
            None => Err(Turn::Broken(
                "the agent opened a session without an id".into(),
            )),
        }
    }

    /// Sends the prompt; when the agent calls its turn off after a refusal,
    /// tells it to go on without the refused tool, at most [`MAX_GO_ON`] times.
    async fn prompt_until_done(&mut self, session_id: &str, prompt: &str) -> Turn {
        let mut text = prompt.to_string();
        for go_on in 0..=MAX_GO_ON {
            let id = self.take_id();
            self.refused.clear();
            let answer = match self.ask(id, &protocol::prompt(id, session_id, &text)).await {
                Ok(answer) => answer,
                Err(turn) => return turn,
            };
            let reason = answer.get("stopReason").and_then(Value::as_str);
            let reason = reason.unwrap_or("none given").to_string();
            // Only a turn called off after a refusal in this same turn gets
            // another chance; any other end, success included, is final.
            if reason != CANCELLED || self.refused.is_empty() {
                return Turn::Ended(reason);
            }
            if go_on < MAX_GO_ON {
                self.notes.push(format!(
                    "harness asked the agent to go on without the refused tool ({} of {MAX_GO_ON})",
                    go_on + 1
                ));
                text = permission::go_on_prompt(&self.refused);
            }
        }
        let last = self
            .refused
            .last()
            .map_or("", |refused| refused.action.as_str());
        Turn::Broken(format!(
            "it ended its turn with `{CANCELLED}` after each refusal, also after the harness \
             asked it {MAX_GO_ON} times to go on without the refused tool (last: `{last}`). \
             Give the role another agent, or change the task so this role does not need it"
        ))
    }

    /// The id for the next request.
    fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Sends the request `line` and reads until its answer, meanwhile
    /// answering the agent's own requests.
    async fn ask(&mut self, id: u64, line: &str) -> Result<Value, Turn> {
        self.send(line).await?;
        loop {
            let next = self.lines.next().await;
            let line = match next {
                Ok(Some(line)) => line,
                Ok(None) => return Err(Turn::Broken("the agent ended before it answered".into())),
                Err(e) => return Err(Turn::Broken(format!("cannot read the agent: {e}"))),
            };
            match protocol::read(&line) {
                Message::Answer { id: got, result } if got == id => {
                    return result.map_err(failed_turn);
                }
                Message::Request { id, method, params } => {
                    let reply = self.reply(&id, &method, &params);
                    self.send(&reply).await?;
                }
                Message::Answer { .. } | Message::Other => {}
            }
        }
    }

    /// The answer to a request of the agent: permission follows the role,
    /// everything else (files, terminals) is not offered.
    fn reply(&mut self, id: &Value, method: &str, params: &Value) -> String {
        if method != "session/request_permission" {
            return protocol::not_offered(id, method);
        }
        if follow_up::from_ended_session(params, &self.ended_sessions) {
            self.notes.push(follow_up::ENDED_SESSION_NOTE.to_string());
            return protocol::answer(id, &follow_up::called_off());
        }
        let (result, refused) = permission::answer(self.place, params);
        if let Some(refused) = refused {
            self.notes.push(refused.note());
            self.refused.push(refused);
        }
        protocol::answer(id, &result)
    }

    async fn send(&mut self, line: &str) -> Result<(), Turn> {
        self.stdin
            .send(line)
            .await
            .map_err(|e| Turn::Broken(format!("cannot write to the agent: {e}")))
    }
}
