//! What the mock does on disk: git commands, project files and handoffs.

use std::fs;
use std::path::Path;
use std::process::Command;

use harness_core::task::agent::RoleJob;
use harness_core::task::handoff::{Handoff, Issue, NextStep, Severity, Verdict};

/// Runs `git` with `args` in `project_dir`, as an agent would; `true` when it worked.
pub(super) fn git_ok(project_dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .current_dir(project_dir)
        .args(args)
        .status()
        .is_ok_and(|status| status.success())
}

/// Writes `(path, contents)` pairs into `project_dir`.
pub(super) fn write_files(project_dir: &Path, files: &[(String, String)]) -> std::io::Result<()> {
    for (path, text) in files {
        let path = project_dir.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, text)?;
    }
    Ok(())
}

/// Writes a correct `notes.md` and `handoff.json` for the job.
pub(super) fn write_result(
    job: &RoleJob,
    verdict: Verdict,
    next: NextStep,
    summary: &str,
) -> std::io::Result<()> {
    write_result_in_round(job, job.round, verdict, next, summary)
}

/// Like [`write_result`], with the round written into `handoff.json` given.
pub(super) fn write_result_in_round(
    job: &RoleJob,
    round: u32,
    verdict: Verdict,
    next: NextStep,
    summary: &str,
) -> std::io::Result<()> {
    let issues = if verdict == Verdict::Rejected {
        vec![Issue {
            severity: Severity::High,
            location: None,
            description: summary.to_string(),
        }]
    } else {
        vec![]
    };
    let handoff = Handoff {
        schema_version: 1,
        task_id: job.task_id.clone(),
        round,
        role: job.role,
        verdict,
        next_role: next,
        summary: summary.to_string(),
        skills_used: vec![],
        files: vec![],
        issues,
        answer_to: None,
        board: vec![],
    };
    fs::write(job.output_dir.join("handoff.json"), handoff.to_json()?)?;
    fs::write(
        job.output_dir.join("notes.md"),
        format!("{:?}: {summary}\n", job.role),
    )
}
