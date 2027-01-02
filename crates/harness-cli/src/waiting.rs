//! What the user can do with a task that waits: one they stopped, one whose changes
//! to CI settings need their approval, and one a limit, a lost connection or a
//! refused login stopped.

use harness_core::task::handoff::{NextStep, Role};
use harness_core::task::{Stage, TaskState, WaitReason};

/// What to say about a task the user stopped, with `role` the one that continues.
pub(crate) fn stopped_by_user_text(role: Role, task_id: &str) -> String {
    format!(
        "You stopped {task_id}; the {role} continues next. Its unfinished changes, if any, \
         stay in the folder for it. Continue with:\n  harness run {task_id}\n\
         or give it a note first:\n  harness approve {task_id} --notes \"...\"\n\
         A note to another role (--to) needs those changes committed or removed first."
    )
}

/// What to say when changes to CI settings wait for the user's approval;
/// `next` is where the approved work goes.
pub(crate) fn ci_change_text(next: NextStep, task_id: &str) -> String {
    let then = match next {
        NextStep::To(role) => format!("the {role} continues"),
        NextStep::Done => "the task is done".to_string(),
    };
    format!(
        "{task_id} changes settings of CI (commands that run on a server, often with the \
         project's secrets), so it needs your approval. See each change \
         in the task's folder with `git log -p -- \":(top)<file>\"`, then approve ({then}):\n  \
         harness approve {task_id}\n\
         or have the developer take the change back:\n  \
         harness reject {task_id} --notes \"...\""
    )
}

/// The changed CI files that wait for the user's approval, one per line, with
/// what to do about them; `None` when the task does not wait for that.
pub(crate) fn ci_change_waiting(state: &TaskState) -> Option<String> {
    let Stage::WaitingForHuman(WaitReason::ApproveCiChange(next)) = state.stage else {
        return None;
    };
    Some(format!(
        "Changed CI settings:\n  {}\n{}",
        state.ci_review.waiting_files.join("\n  "),
        ci_change_text(next, &state.task_id)
    ))
}

/// The role the subscription's limit stopped, and how to go on later.
pub(crate) fn usage_limit_text(role: Role, task_id: &str) -> String {
    format!(
        "The subscription limit stopped the {role}. Its unfinished work is kept and comes \
         back when you run again later:\n  harness run {task_id}"
    )
}

/// The role the time limit stopped, and how to give it more time.
pub(crate) fn timed_out_text(role: Role, task_id: &str) -> String {
    format!(
        "The time limit (agent_timeout_minutes in harness.toml) stopped the {role}. Its \
         unfinished work stays in the folder for the next run. If the step needs more time, raise \
         the limit and commit harness.toml (any other uncommitted change stops the run), \
         then:\n  harness run {task_id}"
    )
}

/// The role whose agent lost the connection for good; `problem` is the agent's message.
pub(crate) fn disconnected_text(role: Role, problem: &str, task_id: &str) -> String {
    format!(
        "The {role} could not reach its model, also after a pause: {problem}\n\
         Its unfinished work is kept. When the connection is back:\n  harness run {task_id}"
    )
}

/// The role whose agent is not signed in; `problem` is the agent's message.
pub(crate) fn signed_out_text(role: Role, problem: &str, task_id: &str) -> String {
    format!(
        "The {role}'s agent is not signed in: {problem}\n\
         Its unfinished work is kept. Sign in with `harness login <agent>` or on the TUI's \
         Agents tab, then:\n  harness run {task_id}"
    )
}

#[cfg(test)]
mod tests {
    use harness_core::task::scenario::Workflow;

    use super::*;

    #[test]
    fn waiting_ci_changes_are_listed_with_both_answers() {
        let mut state = TaskState::new("task-001", Workflow::Task, 5);
        assert_eq!(ci_change_waiting(&state), None);
        state.stage = Stage::WaitingForHuman(WaitReason::ApproveCiChange(NextStep::Done));
        state.ci_review.waiting_files = vec![".gitlab-ci.yml".into()];

        let text = ci_change_waiting(&state).unwrap();

        assert!(text.contains("  .gitlab-ci.yml\n"), "{text}");
        assert!(text.contains("the task is done"), "{text}");
        assert!(text.contains("harness approve task-001"), "{text}");
        assert!(text.contains("harness reject task-001"), "{text}");
    }
}
