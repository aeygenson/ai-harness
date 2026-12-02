//! `drill`: runs `harness drill` and returns what it printed, so an agent can
//! check the brakes for the user (see `crate::drill`).

use std::path::Path;
use std::process::{Command, Stdio};

use harness_core::text::safe;

/// Runs `harness drill` (a few seconds) and returns its lines. `Err` holds the
/// lines too when a brake failed, or why the program could not start.
pub(super) fn drill(harness: &Path) -> Result<String, String> {
    // A program of its own, as from the command line: the drill needs an
    // async runtime and starts `harness` again as its pretend agent.
    let output = Command::new(harness)
        .arg("drill")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot start {}: {e}", harness.display()))?;
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    // Shown to an agent: no control characters, as for every other output.
    let printed = safe(printed.trim_end());
    if output.status.success() {
        Ok(printed)
    } else {
        Err(printed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_of_harness_drill_are_returned() {
        let dir = tempfile::tempdir().unwrap();
        let script = "need-args drill else 3\nprint ✓ the agent makes a git commit\n";
        let harness = harness_fake::install(dir.path(), "harness", script);

        assert_eq!(
            drill(&harness),
            Ok("✓ the agent makes a git commit".to_string())
        );
    }

    #[test]
    fn a_failed_brake_is_an_error_with_the_lines() {
        let dir = tempfile::tempdir().unwrap();
        let script = "print ✗ the agent plants a git hook\nexit 1\n";
        let harness = harness_fake::install(dir.path(), "harness", script);

        assert_eq!(
            drill(&harness),
            Err("✗ the agent plants a git hook".to_string())
        );
    }
}
