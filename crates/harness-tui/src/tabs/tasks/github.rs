//! The GitHub steps of a done task: sending it (its pull request) and
//! merging that pull request, and the bottom line's message about them.

use harness_agents::github::{Folder, Waiting};
use harness_core::config::Config;
use harness_core::git::Repo;
use harness_core::task::branch::task_branch;
use harness_core::task::orchestrator::StopReason;
use harness_core::task::pull_request::PullRequest;
use harness_core::task::store::TaskStore;
use harness_core::task::{Stage, TaskState, WaitReason};
use harness_core::text;

use super::runner::Outcome;
use crate::ui::i18n::I18n;
use crate::ui::message::Message;

/// How many characters of an error go into the bottom line.
const ERROR_CHARS: usize = 300;

/// Sends a done task to GitHub when the project is there (see
/// `harness_agents::github::publish`); `None` when nothing was sent.
pub(super) fn send_to_github(
    repo: &Repo,
    config: &Config,
    store: &TaskStore,
    state: &mut TaskState,
) -> Option<Result<PullRequest, String>> {
    if state.stage != Stage::Done {
        return None;
    }
    harness_agents::github::publish(repo, config, store, state).transpose()
}

/// The work when no role runs: merge the task's pull request when `merge`
/// says how to wait for GitHub, otherwise send the done task to GitHub.
pub(super) fn without_roles(
    merge: Option<Waiting>,
    repo: &Repo,
    config: &Config,
    store: &TaskStore,
    state: &mut TaskState,
) -> (Outcome, bool) {
    let before = (repo.current_branch().ok(), repo.head().ok());
    let (published, merged) = if let Some(mut wait) = merge {
        let merged = harness_agents::github::merge(repo, config, state, &mut wait);
        (None, Some(merged))
    } else {
        (send_to_github(repo, config, store, state), None)
    };
    let outcome = Outcome {
        task: state.task_id.clone(),
        stop: ci_change_stop(state.stage),
        published,
        merged,
    };
    let moved = (repo.current_branch().ok(), repo.head().ok()) != before;
    (outcome, moved)
}

/// The user finished the task, but its changes to CI settings still need their
/// approval: why the task did not end. `None` at any other stage.
fn ci_change_stop(stage: Stage) -> Option<StopReason> {
    match stage {
        Stage::WaitingForHuman(reason @ WaitReason::ApproveCiChange(_)) => {
            Some(StopReason::WaitingForHuman(reason))
        }
        Stage::WaitingForHuman(_) | Stage::Working(_) | Stage::Done => None,
    }
}

/// The message about sending or merging, when the work did one of them.
pub(super) fn github_text(outcome: &Outcome, tr: &I18n) -> Option<Message> {
    let task = &outcome.task;
    // Errors and file names may hold what an agent or GitHub wrote.
    let error = |e: &str| text::safe_line(e, ERROR_CHARS);
    if let Some(published) = &outcome.published {
        return Some(match published {
            Ok(pull_request) => Message::info(tr.f(
                "tasks.published",
                &[("task", task), ("url", &pull_request.url)],
            )),
            Err(e) => Message::error(tr.f(
                "tasks.publish_failed",
                &[("task", task), ("error", &error(e))],
            )),
        });
    }
    let merged = match outcome.merged.as_ref()? {
        Ok(merged) => merged,
        Err(e) => {
            return Some(Message::error(tr.f(
                "tasks.merge_failed",
                &[("task", task), ("error", &error(e))],
            )))
        }
    };
    let number = merged.number.to_string();
    let base = &merged.base;
    let mut message = match &merged.folder {
        Folder::Updated if merged.left_behind => Message::info(tr.f(
            "tasks.merged_left_behind",
            &[
                ("task", task),
                ("number", &number),
                ("base", base),
                ("branch", &task_branch(task)),
            ],
        )),
        Folder::Updated => Message::info(tr.f(
            "tasks.merged",
            &[("task", task), ("number", &number), ("base", base)],
        )),
        Folder::BaseMoved(branch) => {
            // A detached HEAD has no branch name; its commit is not worth showing.
            let branch = branch.as_deref().unwrap_or("HEAD");
            Message::info(tr.f(
                "tasks.merged_base_moved",
                &[
                    ("task", task),
                    ("number", &number),
                    ("base", base),
                    ("branch", &branch),
                ],
            ))
        }
        Folder::Uncommitted(files) => Message::error(tr.f(
            "tasks.merged_uncommitted",
            &[
                ("task", task),
                ("number", &number),
                // File names can be anything an agent created.
                ("files", &error(&files.join(", "))),
            ],
        )),
        Folder::Failed(e) => Message::error(tr.f(
            "tasks.merged_not_updated",
            &[
                ("task", task),
                ("number", &number),
                ("base", base),
                ("error", &error(e)),
            ],
        )),
    };
    // The task's own folder stays when git would not remove it.
    if let Some(reason) = &merged.task_folder_kept {
        message.text.push(' ');
        message
            .text
            .push_str(&tr.f("tasks.task_folder_kept", &[("error", &error(reason))]));
    }
    Some(message)
}

#[cfg(test)]
mod tests {
    use harness_agents::github::Merged;

    use super::*;

    fn merged(folder: Folder) -> Outcome {
        Outcome {
            task: "task-001".into(),
            stop: None,
            published: None,
            merged: Some(Ok(Merged {
                number: 7,
                base: "main".into(),
                folder,
                left_behind: false,
                task_folder_kept: None,
            })),
        }
    }

    #[test]
    fn every_way_a_merge_ends_has_its_message() {
        let tr = I18n::load(None);

        let done = github_text(&merged(Folder::Updated), &tr).unwrap();
        assert!(
            done.text.contains("#7 merged; the project is on main"),
            "{}",
            done.text
        );

        let mut later = merged(Folder::Updated);
        if let Some(Ok(m)) = later.merged.as_mut() {
            m.left_behind = true;
        }
        let later = github_text(&later, &tr).unwrap();
        assert!(
            later.text.contains("stay on harness/task-001"),
            "{}",
            later.text
        );

        let mut kept_folder = merged(Folder::Updated);
        if let Some(Ok(m)) = kept_folder.merged.as_mut() {
            m.task_folder_kept = Some("it has uncommitted changes".into());
        }
        let kept_folder = github_text(&kept_folder, &tr).unwrap();
        assert!(
            kept_folder
                .text
                .contains("The task's own folder stays: it has uncommitted changes"),
            "{}",
            kept_folder.text
        );

        let own = github_text(&merged(Folder::BaseMoved(Some("lisa/ideas".into()))), &tr);
        let own = own.unwrap();
        assert!(
            own.text
                .contains("main here now has the merged work. Your folder stays on lisa/ideas"),
            "{}",
            own.text
        );

        let files = format!("evil\u{1b}[2J{}", "x".repeat(400));
        let kept = github_text(&merged(Folder::Uncommitted(vec![files])), &tr).unwrap();
        assert!(
            kept.text.contains("uncommitted changes in evilxxx"),
            "{}",
            kept.text
        );
        assert!(kept.text.chars().count() < 500, "{}", kept.text);

        let failed = github_text(&merged(Folder::Failed("offline".into())), &tr).unwrap();
        assert!(
            failed.text.contains("main here was not updated: offline"),
            "{}",
            failed.text
        );

        let mut refused = merged(Folder::Updated);
        refused.merged = Some(Err("checks failed".into()));
        let refused = github_text(&refused, &tr).unwrap();
        assert!(
            refused.text.contains("merging stopped: checks failed"),
            "{}",
            refused.text
        );

        // Work that neither sent nor merged has no GitHub message.
        let mut nothing = merged(Folder::Updated);
        nothing.merged = None;
        assert!(github_text(&nothing, &tr).is_none());
    }
}
