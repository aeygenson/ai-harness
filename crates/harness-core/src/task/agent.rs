//! The interface every agent adapter implements: Claude Code, Codex, Antigravity CLI,
//! `DeepSeek` Harness (dsh) and the mock.

use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

use crate::task::handoff::Role;
use crate::task::stop_request::StopRequest;

/// Everything an agent needs to do one role once.
#[derive(Debug, Clone)]
pub struct RoleJob {
    /// The task this job belongs to, for example `task-001`.
    pub task_id: String,
    /// The round the task is in; the handoff must carry the same number.
    pub round: u32,
    /// The role the agent plays in this run.
    pub role: Role,
    /// The project folder: the agent works here.
    pub project_dir: PathBuf,
    /// The full prompt: role instructions, task, previous handoff.
    pub prompt: String,
    /// Where the agent must write `handoff.json` and `notes.md`.
    pub output_dir: PathBuf,
    /// The user's «Stop now» while the agent works: the adapter stops the agent
    /// at once and reports [`RunEnd::StoppedByUser`].
    pub stop: StopRequest,
    /// How long to wait before the agent starts: zero, except after a lost
    /// connection. «Stop now» ends the wait.
    pub start_after: Duration,
}

/// What happened when the agent ran. The handoff itself is read from `output_dir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentOutcome {
    /// How the run ended.
    pub end: RunEnd,
    /// What the agent printed; saved as `agent.log`.
    pub log: String,
}

/// How an agent's run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunEnd {
    /// The agent finished its work (the handoff is checked separately).
    Succeeded,
    /// The agent crashed or exited with an error: one short line for the user.
    Failed(String),
    /// The time limit (`agent_timeout_minutes`) stopped the agent: one short
    /// line for the user. Its unfinished changes stay in the folder, not thrown away.
    TimedOut(String),
    /// The subscription's usage limit stopped the agent.
    UsageLimit,
    /// The agent lost its connection to the model, or the model's server is
    /// overloaded: one short line for the user. Trying again later can help.
    Disconnected(String),
    /// The model's server refused the agent's login: one short line for the
    /// user. Trying again cannot help until the user signs in.
    SignInFailed(String),
    /// The user pressed «Stop now»: the agent was stopped with everything it
    /// started. Its unfinished changes stay in the folder, as after a time limit.
    StoppedByUser,
}

/// Runs one role with some agent.
///
/// The method returns a `Future`: calling it starts nothing until the orchestrator
/// `.await`s it. Writing the return type out (instead of `async fn`) lets us promise
/// the future is `Send`, so it can later run on any Tokio thread. Implementations
/// may still simply write `async fn run(...)`.
pub trait AgentRunner {
    /// Runs the agent for `job` and reports how the run ended, with its output.
    fn run(&self, job: &RoleJob) -> impl Future<Output = AgentOutcome> + Send;
}
