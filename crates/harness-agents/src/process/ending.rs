//! How a finished run turned out, read from what the agent printed.
//!
//! Agents report a used-up subscription, a refused login or a lost connection
//! only as text, so the harness looks for the usual phrases. A wrong guess
//! loses nothing: in all three cases the role's work stays in the folder.

use harness_core::task::agent::RunEnd;

/// A used-up subscription or budget.
const USAGE_LIMIT: &[&str] = &[
    "usage limit",
    "hit your limit",
    // Claude Code names the limit: "You've hit your weekly limit".
    "hit your session limit",
    "hit your weekly limit",
    "hit your opus limit",
    "hit your sonnet limit",
    "spend limit",
    "credit balance is too low",
    "limit reached",
    "rate limit",
    // Google: "You have exhausted your daily quota", RESOURCE_EXHAUSTED.
    "exhausted your",
    "resource_exhausted",
];

/// A login that is missing, expired or refused.
const SIGNED_OUT: &[&str] = &[
    "not logged in",
    "please run /login",
    "login expired",
    "failed to authenticate",
    "authentication required",
    "invalid api key",
    "invalid authentication credentials",
    "oauth token revoked",
    "oauth token has expired",
    "401 unauthorized",
    "refresh token was",
    "refresh token has",
];

/// A lost connection, or a server that is overloaded or broken for a moment.
const DISCONNECTED: &[&str] = &[
    "connection error",
    "connection closed",
    "connection lost",
    "connection reset",
    "connection refused",
    "connection dropped",
    "unable to connect",
    "can't reach the api",
    "no internet route",
    "stream disconnected",
    "error sending request",
    "network error",
    "fetch failed",
    "socket hang up",
    "socket is closed",
    "request timed out",
    "no response from api",
    "response stalled",
    "response stopped arriving",
    "went to sleep mid-response",
    "overloaded",
    "internal server error",
    "bad gateway",
    "service unavailable",
    "gateway timeout",
    "econnreset",
    "econnrefused",
    "enotfound",
    "etimedout",
    "enetunreach",
    "eai_again",
];

/// How a run that finished turned out. `done` says the agent did its work;
/// otherwise `message` says why not. A used-up subscription (seen in
/// `message` or `stderr`), a refused login and a lost connection are told
/// apart from other failures: the harness repeats only what can get better.
///
/// For the last two, only the last line of `stderr` counts: earlier lines are
/// often about something else, such as an MCP server that did not answer.
pub fn run_end(done: bool, message: String, stderr: &str) -> RunEnd {
    if done {
        return RunEnd::Succeeded;
    }
    if has_any(&format!("{message}\n{stderr}"), USAGE_LIMIT) {
        return RunEnd::UsageLimit;
    }
    let last = stderr.lines().rfind(|line| !line.trim().is_empty());
    let reason = format!("{message}\n{}", last.unwrap_or_default());
    // The login first: Codex says "exceeded retry limit, last status: 401
    // Unauthorized" after it tried to connect again by itself.
    if has_any(&reason, SIGNED_OUT) {
        RunEnd::SignInFailed(message)
    } else if has_any(&reason, DISCONNECTED) {
        RunEnd::Disconnected(message)
    } else {
        RunEnd::Failed(message)
    }
}

/// Does `text` contain one of `phrases` (written in lower case)?
fn has_any(text: &str, phrases: &[&str]) -> bool {
    let text = text.to_lowercase();
    phrases.iter().any(|phrase| text.contains(phrase))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How a failed run with this message and nothing on stderr ends.
    fn end(message: &str) -> RunEnd {
        run_end(false, message.into(), "")
    }

    #[test]
    fn a_used_up_subscription_is_recognised() {
        for message in [
            "Claude AI usage limit reached|1759000000",
            "You've hit your limit · resets 5pm",
            "You've hit your weekly limit · resets Monday",
            "AGY_ERROR: {\"status\":\"RESOURCE_EXHAUSTED\"}",
        ] {
            assert_eq!(end(message), RunEnd::UsageLimit, "{message}");
        }
    }

    #[test]
    fn a_refused_login_is_recognised() {
        for message in [
            "Not logged in · Please run /login",
            "API Error: 401 Invalid authentication credentials",
            "exceeded retry limit, last status: 401 Unauthorized",
        ] {
            assert_eq!(
                end(message),
                RunEnd::SignInFailed(message.into()),
                "{message}"
            );
        }
    }

    #[test]
    fn a_lost_connection_is_recognised() {
        for message in [
            "API Error: Connection closed mid-response",
            "Unable to connect to API (ECONNREFUSED)",
            "API Error: Repeated 529 Overloaded errors",
            "stream disconnected before completion: error sending request",
        ] {
            assert_eq!(
                end(message),
                RunEnd::Disconnected(message.into()),
                "{message}"
            );
        }
    }

    #[test]
    fn other_failures_and_finished_work_stay_what_they_are() {
        let crash = "the agent crashed";

        assert_eq!(end(crash), RunEnd::Failed(crash.into()));
        assert_eq!(
            run_end(true, String::new(), "connection reset"),
            RunEnd::Succeeded
        );
    }

    #[test]
    fn only_the_last_line_of_stderr_explains_a_failure() {
        let early = "mcp server: connection refused\npanicked\n";
        let late = "starting\nerror sending request for url\n\n";

        assert!(matches!(
            run_end(false, "exited".into(), early),
            RunEnd::Failed(_)
        ));
        assert!(matches!(
            run_end(false, "exited".into(), late),
            RunEnd::Disconnected(_)
        ));
    }
}
