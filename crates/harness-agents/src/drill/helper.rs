//! The pretend agent of the process drills: `harness drill-agent HEARTBEAT`.
//!
//! It starts a helper (`harness drill-agent HEARTBEAT --helper`) and waits,
//! like an agent that left a test server running. The helper writes a growing
//! number into the heartbeat file several times a second, so the drill can
//! see whether it still runs without any system-specific process listing.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How often the helper writes its heartbeat.
pub(super) const BEAT_PAUSE: Duration = Duration::from_millis(100);

/// How long the agent and its helper live at most. A drill whose brake
/// failed must not leave a program running for ever on the user's computer.
const LIFETIME: Duration = Duration::from_secs(60);

/// The flag that makes the program the helper rather than the agent (the
/// `helper` field of the CLI's hidden command, which `clap` spells this way).
const HELPER_FLAG: &str = "--helper";

/// Plays the agent (or, with `helper`, its helper) until it is stopped or
/// [`LIFETIME`] has passed. Returns the exit code of the program.
///
/// Side effects: the agent starts the `harness` program again; the helper
/// writes `heartbeat`.
pub fn act_as_agent(heartbeat: &Path, helper: bool) -> i32 {
    if helper {
        beat(heartbeat);
        return 0;
    }
    let Ok(program) = std::env::current_exe() else {
        return 1;
    };
    // Not in a process group of its own: like a real agent's background
    // job, it must be stopped together with the agent.
    let started = Command::new(program)
        .arg(super::DRILL_AGENT_COMMAND)
        .arg(heartbeat)
        .arg(HELPER_FLAG)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if started.is_err() {
        return 1;
    }
    // The helper is not waited for: the agent only pretends to work.
    thread::sleep(LIFETIME);
    0
}

/// Writes 1, 2, 3, ... into `heartbeat` until a write fails (the drill's
/// folder is gone) or [`LIFETIME`] has passed.
fn beat(heartbeat: &Path) {
    let start = Instant::now();
    let mut count: u64 = 0;
    while start.elapsed() < LIFETIME {
        count += 1;
        if fs::write(heartbeat, count.to_string()).is_err() {
            return;
        }
        thread::sleep(BEAT_PAUSE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_helper_stops_when_its_folder_is_gone() {
        // A heartbeat in a folder that does not exist: the first write fails.
        let dir = tempfile::tempdir().unwrap();
        let heartbeat = dir.path().join("gone/heartbeat");

        let started = Instant::now();
        act_as_agent(&heartbeat, true);

        assert!(started.elapsed() < LIFETIME);
        assert!(!heartbeat.exists());
    }
}
