//! A task that waits for the user: what to tell them, and whether sending the
//! work to a role refuses it.

use harness_core::task::handoff::{NextStep, Role};
use harness_core::task::{Stage, WaitReason};

use crate::ui::i18n::I18n;
use crate::ui::message::Message;

/// The message when the task waits for the user, for `reason`.
pub(super) fn waiting_text(reason: WaitReason, task: &str, tr: &I18n) -> Message {
    // `tr.f` takes `&dyn Display`; a `&str` is unsized behind it, a `&&str` is not.
    let task = &task;
    let role = |role: Role| role.as_str();
    match reason {
        WaitReason::ApproveDesign => Message::info(tr.f("tasks.stop_design", &[("task", task)])),
        WaitReason::AcceptResult => Message::info(tr.f("tasks.stop_accept", &[("task", task)])),
        WaitReason::RoleAskedForHelp(r) => {
            Message::info(tr.f("tasks.stop_help", &[("task", task), ("role", &role(r))]))
        }
        WaitReason::RoundLimitReached => {
            Message::error(tr.f("tasks.stop_rounds", &[("task", task)]))
        }
        WaitReason::ApproveNewApproach => {
            Message::info(tr.f("tasks.stop_rethink", &[("task", task)]))
        }
        WaitReason::ApproveCiChange(NextStep::To(r)) => {
            Message::info(tr.f("tasks.stop_ci", &[("task", task), ("role", &role(r))]))
        }
        WaitReason::ApproveCiChange(NextStep::Done) => {
            Message::info(tr.f("tasks.stop_ci_done", &[("task", task)]))
        }
        WaitReason::StoppedByUser(r) => {
            Message::info(tr.f("tasks.stop_by_user", &[("task", task), ("role", &role(r))]))
        }
    }
}

/// Does sending the work to `role` at `stage` reject it? Sending the design
/// back to the architect does, and so does sending a result the user did not
/// accept to any role. Changes to CI settings are approved only by letting the
/// work go on where it was going.
pub(super) fn rejects(stage: Stage, role: Role) -> bool {
    match stage {
        Stage::WaitingForHuman(WaitReason::ApproveDesign) => role == Role::Architect,
        Stage::WaitingForHuman(WaitReason::AcceptResult) => true,
        Stage::WaitingForHuman(WaitReason::ApproveCiChange(next)) => next != NextStep::To(role),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_letting_the_work_go_on_approves_changes_to_ci() {
        let next = NextStep::To(Role::Architect);
        let stage = Stage::WaitingForHuman(WaitReason::ApproveCiChange(next));

        assert!(!rejects(stage, Role::Architect));
        assert!(rejects(stage, Role::Developer));
        assert!(rejects(stage, Role::Tester));
    }
}
