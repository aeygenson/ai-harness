//! Getting a role's job ready: its prompt, and the manifest saved with the step.

use std::time::Duration;

use crate::git::Repo;
use crate::task::agent::RoleJob;
use crate::task::board::Board;
use crate::task::facts;
use crate::task::handoff::Role;
use crate::task::manifest::{self, Manifest};
use crate::task::prompt;
use crate::task::rethink;
use crate::task::routes::ArchitectJob;
use crate::task::store::{StoreError, TaskStore};
use crate::task::TaskState;

use super::{role_note, RunSetup};

/// What the role's earlier attempts left for this one.
#[derive(Debug, Clone, Copy)]
pub(super) struct Earlier<'a> {
    /// Unfinished work in the folder that the agent continues from.
    pub resumed: Option<&'a [String]>,
    /// Why the previous attempt in this run was not accepted.
    pub retry_reason: Option<&'a str>,
    /// How long to wait first (after a lost connection).
    pub pause: Duration,
}

impl<'a> Earlier<'a> {
    /// What an attempt gets: the resumed files, and `problem` of the attempt
    /// before (empty on the first attempt, so then no reason is given).
    pub(super) fn new(resumed: Option<&'a [String]>, problem: &'a str, pause: Duration) -> Self {
        Self {
            resumed,
            retry_reason: (!problem.is_empty()).then_some(problem),
            pause,
        }
    }
}

/// The job for `role` (an empty inbox, the full prompt) and the manifest
/// that is saved with the step if the role's work is accepted.
pub(super) fn prepare_job(
    repo: &Repo,
    store: &TaskStore,
    state: &TaskState,
    role: Role,
    setup: RunSetup<'_>,
    earlier: Earlier<'_>,
) -> Result<(RoleJob, Manifest), StoreError> {
    let output_dir = store.prepare_inbox()?;
    let steps = store.steps()?;
    let mut facts = facts::text(repo, &steps);
    // A rethink needs the whole story of the loop, not only the last step.
    if role == Role::Architect && state.architect_job == ArchitectJob::Rethink {
        facts.push_str(&rethink::history_text(&steps));
    }
    let skills = setup.skills.for_role(role);
    let user_note = role_note::read(store, state, role);
    let board = setup
        .fact_board()
        .then(|| Board::build(steps.iter().map(|step| &step.handoff), &state.restores));
    let context = prompt::Context {
        description: &store.description()?,
        previous: steps.last().map(|step| &step.handoff),
        facts: &facts,
        board: board.as_ref(),
        skills: &skills,
        resumed: earlier.resumed,
        retry_reason: earlier.retry_reason,
        user_note: user_note.as_deref(),
    };
    let prompt = prompt::build(role, state, context, &output_dir);
    let manifest = manifest::build(role, setup.agents, &skills, &prompt);
    let job = RoleJob {
        task_id: state.task_id.clone(),
        round: state.round,
        role,
        project_dir: repo.root().to_path_buf(),
        prompt,
        output_dir,
        stop: setup.stop.clone(),
        start_after: earlier.pause,
    };
    Ok((job, manifest))
}
