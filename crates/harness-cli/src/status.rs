//! `harness status`: where a task stands, read from its working folder or,
//! when its branch is not checked out, from its saved copy.

use std::path::Path;

use anyhow::Result;
use harness_core::task::{Stage, WaitReason};

use crate::decide::step_name;
use crate::waiting::ci_change_waiting;
use crate::{open_repo, read_task};

/// `harness status`: the task's round and stage, and one line per handoff.
pub(crate) fn status(project: &Path, task_id: &str) -> Result<()> {
    let repo = open_repo(project)?;
    let (store, state, saved_copy) = read_task(&repo, task_id)?;
    println!(
        "{task_id}: round {} of {}, {:?}",
        state.round, state.max_rounds, state.stage
    );
    if saved_copy {
        println!("  read from the saved copy in .git/harness/runs: its branch is not checked out");
    }
    if let Stage::WaitingForHuman(WaitReason::StoppedByUser(role)) = state.stage {
        println!("  stopped by the user; `harness run {task_id}` continues the {role}");
    }
    if let Some(text) = ci_change_waiting(&state) {
        println!("{text}");
    }
    if let Some(page) = state.pull_request.as_ref().and_then(|p| p.page()) {
        println!("  pull request: {page}");
    }
    // The step's folder comes first: `harness reject --restore` takes it.
    for step in store.steps()? {
        let handoff = &step.handoff;
        println!(
            "  {} {:?} {:?} -> {:?}: {}",
            step_name(&store, &step.dir),
            handoff.role,
            handoff.verdict,
            handoff.next_role,
            handoff.summary
        );
    }
    Ok(())
}
