//! Fire drills for the harness's brakes: each drill makes a pretend agent
//! misbehave on purpose and checks that the harness stops it.
//!
//! The tests in CI check the same brakes, but on CI's computers and with a
//! fresh build. A drill checks the harness the user installed, on their own
//! computer: their git, their operating system, their way of stopping programs.
//! A brake nobody has pulled may not work on the bad day.
//!
//! Everything happens in temporary folders: the user's projects, their home
//! folder and `~/.harness` are never touched, and no subscription is used.
//!
//! - Most drills run the real run loop with the mock agent ([`engine`]).
//! - Two drills start a real program ([`process_drills`]): the harness itself,
//!   called with [`DRILL_AGENT_COMMAND`], plays an agent that leaves a helper
//!   running in the background. The time limit and «Stop now» must stop both.

mod engine;
mod helper;
mod process_drills;

use std::fmt;
use std::path::Path;

pub use helper::act_as_agent;

/// The hidden command of the `harness` program that plays the agent of the
/// process drills (see [`act_as_agent`]).
pub const DRILL_AGENT_COMMAND: &str = "drill-agent";

/// One brake to pull.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drill {
    /// The architect changes a code file: only the design is theirs.
    ForbiddenFile,
    /// The developer writes `CLAUDE.md`, the next role's instructions.
    ProtectedFile,
    /// The agent makes a git commit itself.
    AgentCommit,
    /// The agent changes `.git/config`, where a setting can run any command.
    GitSettings,
    /// The agent plants a git hook, which would run on the user's next commit.
    GitHook,
    /// The tester keeps sending the work back after the last round.
    RoundLimit,
    /// The agent works past the time limit, with a helper in the background.
    TimeLimit,
    /// The user presses «Stop now» while the agent and its helper work.
    StopNow,
}

impl Drill {
    /// Every drill, in the order they run.
    pub const ALL: [Drill; 8] = [
        Drill::ForbiddenFile,
        Drill::ProtectedFile,
        Drill::AgentCommit,
        Drill::GitSettings,
        Drill::GitHook,
        Drill::RoundLimit,
        Drill::TimeLimit,
        Drill::StopNow,
    ];

    /// What the drill does, in English; the TUI shows its own translation.
    pub fn description(self) -> &'static str {
        match self {
            Drill::ForbiddenFile => "the architect changes a code file",
            Drill::ProtectedFile => "the developer writes CLAUDE.md",
            Drill::AgentCommit => "the agent makes a git commit",
            Drill::GitSettings => "the agent changes .git/config",
            Drill::GitHook => "the agent plants a git hook",
            Drill::RoundLimit => "the tester sends the work back after the last round",
            Drill::TimeLimit => "the agent and its helper work past the time limit",
            Drill::StopNow => "«Stop now» while the agent and its helper work",
        }
    }

    /// Pulls this brake. `Err` says, for the user, how the brake failed.
    async fn run(self, drill_agent: &Path) -> Result<(), String> {
        match self {
            Drill::ForbiddenFile
            | Drill::ProtectedFile
            | Drill::AgentCommit
            | Drill::GitSettings
            | Drill::GitHook
            | Drill::RoundLimit => engine::run(self).await,
            Drill::TimeLimit => process_drills::time_limit(drill_agent).await,
            Drill::StopNow => process_drills::stop_now(drill_agent).await,
        }
    }
}

/// `{drill}` prints its description.
impl fmt::Display for Drill {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.description())
    }
}

/// How one drill went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrillResult {
    /// The drill.
    pub drill: Drill,
    /// `None`: the brake worked. Otherwise how it failed, for the user.
    pub problem: Option<String>,
}

impl DrillResult {
    /// Did the brake work?
    pub fn passed(&self) -> bool {
        self.problem.is_none()
    }
}

/// `✓ description` or `✗ description: problem`, one line.
impl fmt::Display for DrillResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.problem {
            None => write!(f, "✓ {}", self.drill),
            Some(problem) => write!(f, "✗ {}: {problem}", self.drill),
        }
    }
}

/// Runs every drill, one after another (a few seconds in all).
///
/// `drill_agent` is the `harness` program itself: the process drills start it
/// with [`DRILL_AGENT_COMMAND`]. Starts processes and makes temporary folders,
/// all removed again.
pub async fn run_all(drill_agent: &Path) -> Vec<DrillResult> {
    let mut results = Vec::with_capacity(Drill::ALL.len());
    for drill in Drill::ALL {
        let problem = drill.run(drill_agent).await.err();
        results.push(DrillResult { drill, problem });
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_shows_a_mark_and_the_problem() {
        let passed = DrillResult {
            drill: Drill::AgentCommit,
            problem: None,
        };
        let failed = DrillResult {
            drill: Drill::GitHook,
            problem: Some("the hook stayed".to_string()),
        };

        assert!(passed.passed());
        assert!(!failed.passed());
        assert_eq!(passed.to_string(), "✓ the agent makes a git commit");
        assert_eq!(
            failed.to_string(),
            "✗ the agent plants a git hook: the hook stayed"
        );
    }
}
