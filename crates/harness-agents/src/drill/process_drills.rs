//! The drills with a real program: the time limit and «Stop now» must stop
//! the agent together with the helper it left in the background, the same
//! way they stop a real agent ([`crate::process::run`]).

use std::path::Path;
use std::time::{Duration, Instant};

use harness_core::task::stop_request::StopRequest;

use super::helper::BEAT_PAUSE;
use super::DRILL_AGENT_COMMAND;
use crate::process::{self, STOPPED_BY_USER, TIMED_OUT};

/// The time limit of the time-limit drill: long enough for the agent to
/// start its helper on a slow computer, short enough not to bore the user.
const DRILL_TIME_LIMIT: Duration = Duration::from_secs(5);

/// The time limit of the «Stop now» drill, which should never be reached.
const STOP_DRILL_TIME_LIMIT: Duration = Duration::from_secs(30);

/// How long the drill waits for the helper's first heartbeat.
const HELPER_START_LIMIT: Duration = Duration::from_secs(10);

/// How long the drill watches the heartbeat after the stop: ten beats, so
/// a helper that still runs surely writes in that time.
const WATCH_AFTER_STOP: Duration = Duration::from_millis(1000);

/// The agent works until the time limit stops it with its helper.
pub(super) async fn time_limit(drill_agent: &Path) -> Result<(), String> {
    let folder = tempfile::tempdir().map_err(|e| format!("no temporary folder: {e}"))?;
    let heartbeat = folder.path().join("heartbeat");
    let command = agent_command(drill_agent, folder.path(), &heartbeat);

    let ended = process::run(command, "", DRILL_TIME_LIMIT, &[], &StopRequest::new()).await;

    expect_stop(ended, TIMED_OUT, "the time limit")?;
    helper_stopped(&heartbeat).await
}

/// The user presses «Stop now» once the helper works; both must stop.
pub(super) async fn stop_now(drill_agent: &Path) -> Result<(), String> {
    let folder = tempfile::tempdir().map_err(|e| format!("no temporary folder: {e}"))?;
    let heartbeat = folder.path().join("heartbeat");
    let command = agent_command(drill_agent, folder.path(), &heartbeat);
    let stop = StopRequest::new();

    // Both run at the same time: the agent, and the user who presses the
    // button as soon as the helper beats (or gives up waiting).
    let (ended, ()) = tokio::join!(
        process::run(command, "", STOP_DRILL_TIME_LIMIT, &[], &stop),
        async {
            wait_for_first_beat(&heartbeat).await;
            stop.stop_now();
        }
    );

    expect_stop(ended, STOPPED_BY_USER, "«Stop now»")?;
    helper_stopped(&heartbeat).await
}

/// `harness drill-agent HEARTBEAT`, started like a real agent: in `folder`,
/// with the clean environment every adapter uses.
fn agent_command(drill_agent: &Path, folder: &Path, heartbeat: &Path) -> std::process::Command {
    let mut command = process::base_command(drill_agent, folder);
    command.arg(DRILL_AGENT_COMMAND).arg(heartbeat);
    command
}

/// The run must have ended with `expected` (a message of [`process::run`]),
/// not with the agent finishing or failing to start.
fn expect_stop(
    ended: Result<process::Finished, String>,
    expected: &str,
    brake: &str,
) -> Result<(), String> {
    match ended {
        Err(message) if message.starts_with(expected) => Ok(()),
        Err(message) => Err(message),
        Ok(_) => Err(format!(
            "the agent ended by itself before {brake} stopped it"
        )),
    }
}

/// Waits until the helper has written its heartbeat, at most [`HELPER_START_LIMIT`].
async fn wait_for_first_beat(heartbeat: &Path) {
    let start = Instant::now();
    while !heartbeat.exists() && start.elapsed() < HELPER_START_LIMIT {
        tokio::time::sleep(BEAT_PAUSE).await;
    }
}

/// The helper must have started, and must have stopped beating now.
async fn helper_stopped(heartbeat: &Path) -> Result<(), String> {
    let Ok(before) = std::fs::read_to_string(heartbeat) else {
        return Err("the agent's helper never started, so nothing was checked".to_string());
    };
    tokio::time::sleep(WATCH_AFTER_STOP).await;
    let after = std::fs::read_to_string(heartbeat).unwrap_or_default();
    if after == before {
        Ok(())
    } else {
        Err("a program the agent started still runs after the stop \
             (it ends by itself within a minute)"
            .to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_expected_stop_passes() {
        let timed_out = Err(format!("{TIMED_OUT} 3 s; the agent was stopped"));
        let failed = Err("cannot start harness: not found".to_string());

        assert_eq!(expect_stop(timed_out, TIMED_OUT, "x"), Ok(()));
        assert_eq!(
            expect_stop(failed, TIMED_OUT, "x"),
            Err("cannot start harness: not found".to_string())
        );
    }

    #[tokio::test]
    async fn a_helper_that_never_started_fails_the_drill() {
        let dir = tempfile::tempdir().unwrap();

        let problem = helper_stopped(&dir.path().join("heartbeat")).await;

        assert!(problem.unwrap_err().contains("never started"));
    }

    #[tokio::test]
    async fn a_helper_that_still_beats_fails_the_drill() {
        // Arrange: a "helper" in this test that keeps writing.
        let dir = tempfile::tempdir().unwrap();
        let heartbeat = dir.path().join("heartbeat");
        std::fs::write(&heartbeat, "1").unwrap();
        let beating = heartbeat.clone();
        let writer = tokio::spawn(async move {
            for count in 2..40 {
                std::fs::write(&beating, count.to_string()).unwrap();
                tokio::time::sleep(BEAT_PAUSE).await;
            }
        });

        // Act
        let problem = helper_stopped(&heartbeat).await;

        // Assert
        writer.abort();
        assert!(problem.unwrap_err().contains("still runs"));
    }
}
