//! The eval's hidden probe tests: copied into a run's folder after the role
//! finished, so the role never saw them, and run there.

use std::process::Command;
use std::time::Duration;

use harness_core::eval::plan::Plan;
use harness_core::plugins::copy_dir;
use harness_core::secret::hide;
use harness_core::text::safe;

use crate::install::credentials::{self, Secret};
use crate::install::models::finish_within;

/// How long the probes of one run may take; a project's whole test suite
/// fits in this, and a hanging test must not stop the eval forever.
const PROBE_TIME_LIMIT: Duration = Duration::from_mins(10);

/// Copies the probes from the eval's folder into `run_folder` and runs the
/// plan's probe command there. Returns whether it passed and what it printed.
pub(super) fn run(
    plan: &Plan,
    eval_dir: &std::path::Path,
    run_folder: &std::path::Path,
) -> (bool, String) {
    if plan.probe_command.trim().is_empty() {
        return (
            false,
            "plan.toml has no probe_command, so no probes ran (0 probe points).".to_string(),
        );
    }
    let from = eval_dir.join(&plan.probes);
    if from.is_dir() {
        if let Err(e) = copy_dir(&from, &run_folder.join(&plan.probes)) {
            return (false, format!("cannot copy the probes: {e}"));
        }
    }
    let (shell, flags) = harness_platform::program::shell();
    let mut command = Command::new(shell);
    command
        .args(flags)
        .arg(&plan.probe_command)
        .current_dir(run_folder);
    // This waits without `await`: the runs go one after another, so
    // nothing else needs the thread meanwhile.
    match finish_within(command, "", PROBE_TIME_LIMIT) {
        Ok(finished) => {
            let printed = format!("{}{}", finished.stdout, finished.stderr);
            (finished.status.success(), hide_secrets(&printed))
        }
        Err(e) => (false, e),
    }
}

/// `text` without the saved secrets and control characters.
pub(super) fn hide_secrets(text: &str) -> String {
    let secrets = credentials::default_dir().map_or_default(|dir| credentials::saved_secrets(&dir));
    let secrets: Vec<&str> = secrets.iter().map(Secret::expose).collect();
    safe(&hide(text, &secrets))
}
