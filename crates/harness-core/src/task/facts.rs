//! What the earlier steps of a task really changed, taken from git by the
//! harness itself, for the prompt of the next role.
//!
//! A handoff is written by an agent, so it can be wrong or even made up: a
//! Developer could leave a file out of `files` so the Tester and Security
//! never look at it. The harness commits every role's work itself (an agent
//! may not commit, see [`crate::task::orchestrator`]), so the commit of a step
//! is a fact no agent can fake. The next role gets these facts, and every
//! difference from what the handoff says is pointed out. A difference is not
//! a reason to refuse the work (agents are often a little inaccurate), only
//! something for the next role to look at.
//!
//! The same commit also shows whether a step weakened the project's checks
//! (a skipped test, a silenced linter) or left something behind (debug
//! output, another repository, build output); see [`crate::task::weakened`].

use std::fmt::Write as _;
use std::path::Path;

use crate::git::{Repo, HARNESS_DIR};
use crate::task::handoff::{FileAction, FileChange, Role};
use crate::task::store::Step;
use crate::task::weakened::{self, Kind, Sign, MAX_SIGNS_SHOWN};
use crate::text;

/// At most this many files are named for one step, so a step that changed
/// thousands of files does not fill the whole prompt.
const MAX_FILES_SHOWN: usize = 50;

/// A file name in the prompt is cut after this many characters.
const MAX_PATH_CHARS: usize = 300;

/// One file a step's commit changed, as git reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Changed {
    /// `A` added, `M` changed, `D` deleted (as `git show --name-status`).
    status: char,
    /// The file's path inside the project, with `/`.
    path: String,
}

/// Where a step's handoff and its commit disagree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Mismatch {
    /// Files the commit changed that the handoff does not list as changed.
    not_listed: Vec<String>,
    /// Files the handoff lists as created, modified or deleted that the
    /// commit did not change.
    not_changed: Vec<String>,
}

/// Compares what a handoff says the role changed with what its commit changed.
/// Only paths are compared: "created" for a changed file is not a mismatch.
fn compare(listed: &[FileChange], changed: &[Changed]) -> Mismatch {
    // A file listed only as "read" counts as not listed if it was changed.
    let listed_changes: Vec<&str> = listed
        .iter()
        .filter(|file| file.action != FileAction::Read)
        .map(|file| file.path.as_str())
        .collect();
    let not_listed = changed
        .iter()
        .filter(|file| !listed_changes.contains(&file.path.as_str()))
        .map(|file| file.path.clone())
        .collect();
    let not_changed = listed_changes
        .iter()
        .filter(|path| !changed.iter().any(|file| file.path == **path))
        .map(|path| (*path).to_string())
        .collect();
    Mismatch {
        not_listed,
        not_changed,
    }
}

/// The project files the commit of `step` changed, without the harness's own
/// records in `.harness/`. `None` if the step has no commit yet.
fn changed_by(repo: &Repo, step: &Step) -> Option<Vec<Changed>> {
    let files = repo.files_of_commit_adding(&handoff_path(repo, step)?)?;
    Some(
        files
            .into_iter()
            .filter(|(_, path)| !Path::new(path).starts_with(HARNESS_DIR))
            .map(|(status, path)| Changed { status, path })
            .collect(),
    )
}

/// The step's `handoff.json` relative to the project, with `/`: the commit
/// that added it is the step's commit.
fn handoff_path(repo: &Repo, step: &Step) -> Option<String> {
    let handoff = step.dir.join("handoff.json");
    let relative = handoff.strip_prefix(repo.root()).unwrap_or(&handoff);
    Some(relative.to_str()?.replace('\\', "/"))
}

/// The lines about weakened checks in the step's commit, or an empty string
/// when there are none. A diff that cannot be read is said so: "not checked"
/// must never look the same as "nothing found".
fn weakened_text(repo: &Repo, step: &Step) -> String {
    let patch = handoff_path(repo, step).and_then(|path| repo.patch_of_commit_adding(&path));
    let Some(patch) = patch else {
        return "  Its diff could not be read, so it was not checked for weakened tests \
                or checks.\n"
            .to_string();
    };
    let signs = weakened::signs(&patch, HARNESS_DIR);
    if signs.is_empty() {
        return String::new();
    }
    let mut text = "  Signs that it may have weakened the project's checks or left \
                    something behind (look at each; it can be right, but it needs a \
                    reason):\n"
        .to_string();
    for sign in signs.iter().take(MAX_SIGNS_SHOWN) {
        text.push_str(&sign_line(sign));
    }
    if signs.len() > MAX_SIGNS_SHOWN {
        let _ = writeln!(text, "    and {} more", signs.len() - MAX_SIGNS_SHOWN);
    }
    text
}

/// `    test skipped: tests/a.rs (2 lines)\n`; a build folder counts files,
/// a repository is named alone.
fn sign_line(sign: &Sign) -> String {
    let path = text::safe_line(&sign.path, MAX_PATH_CHARS);
    let count = match sign.kind {
        Kind::NestedRepository => return format!("    {}: {path}\n", sign.kind),
        Kind::BuildOutput if sign.lines == 1 => "file",
        Kind::BuildOutput => "files",
        _ if sign.lines == 1 => "line",
        _ => "lines",
    };
    format!("    {}: {path} ({} {count})\n", sign.kind, sign.lines)
}

/// The "facts from the harness" part of the prompt: for every AI step so
/// far, the files its commit changed, where its handoff disagrees, and
/// signs that it weakened the project's checks.
/// Empty when there is no such step yet.
pub fn text(repo: &Repo, steps: &[Step]) -> String {
    let mut text = String::new();
    // The user's decisions change no project files, so they are left out.
    for step in steps.iter().filter(|step| step.handoff.role != Role::Human) {
        let handoff = &step.handoff;
        let _ = write!(text, "- round {}, {}: ", handoff.round, handoff.role);
        let Some(changed) = changed_by(repo, step) else {
            text.push_str("no commit found\n");
            continue;
        };
        text.push_str(&changed_list(&changed));
        let mismatch = compare(&handoff.files, &changed);
        if !mismatch.not_listed.is_empty() {
            let _ = writeln!(
                text,
                "  Its handoff does not mention these changed files: {}",
                paths(&mismatch.not_listed)
            );
        }
        if !mismatch.not_changed.is_empty() {
            let _ = writeln!(
                text,
                "  Its handoff lists these files, but the step did not change them: {}",
                paths(&mismatch.not_changed)
            );
        }
        text.push_str(&weakened_text(repo, step));
    }
    if text.is_empty() {
        return text;
    }
    format!(
        "Facts from the harness (taken from git; no agent wrote them). \
         What each earlier step really changed:\n{text}\n"
    )
}

/// `created a.txt, modified b.txt\n`, or `changed no project files\n`.
fn changed_list(changed: &[Changed]) -> String {
    if changed.is_empty() {
        return "changed no project files\n".to_string();
    }
    let names: Vec<String> = changed
        .iter()
        .take(MAX_FILES_SHOWN)
        .map(|file| {
            let how = match file.status {
                'A' => "created",
                'D' => "deleted",
                _ => "modified",
            };
            format!("{how} {}", text::safe_line(&file.path, MAX_PATH_CHARS))
        })
        .collect();
    format!("{}{}\n", names.join(", "), more(changed.len()))
}

/// The paths joined with commas, at most [`MAX_FILES_SHOWN`] of them.
fn paths(list: &[String]) -> String {
    let names: Vec<String> = list
        .iter()
        .take(MAX_FILES_SHOWN)
        .map(|path| text::safe_line(path, MAX_PATH_CHARS))
        .collect();
    format!("{}{}", names.join(", "), more(list.len()))
}

/// `, and 7 more` when `count` is over [`MAX_FILES_SHOWN`].
fn more(count: usize) -> String {
    if count > MAX_FILES_SHOWN {
        format!(", and {} more", count - MAX_FILES_SHOWN)
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(path: &str, action: FileAction) -> FileChange {
        FileChange {
            path: path.to_string(),
            action,
        }
    }

    fn changed(status: char, path: &str) -> Changed {
        Changed {
            status,
            path: path.to_string(),
        }
    }

    #[test]
    fn a_handoff_that_matches_its_commit_has_no_mismatch() {
        let files = [
            listed("a.txt", FileAction::Created),
            listed("b.txt", FileAction::Modified),
            listed("c.txt", FileAction::Read),
        ];
        // "created" for a modified file is not a mismatch: only paths count.
        let commit = [changed('M', "a.txt"), changed('M', "b.txt")];

        assert_eq!(compare(&files, &commit), Mismatch::default());
    }

    #[test]
    fn files_left_out_or_made_up_are_found() {
        let files = [
            listed("a.txt", FileAction::Modified),
            listed("ghost.txt", FileAction::Created),
            listed("secret.txt", FileAction::Read),
        ];
        let commit = [changed('M', "a.txt"), changed('M', "secret.txt")];

        let mismatch = compare(&files, &commit);

        assert_eq!(mismatch.not_listed, ["secret.txt"]);
        assert_eq!(mismatch.not_changed, ["ghost.txt"]);
    }

    #[test]
    fn a_long_list_of_changes_is_cut() {
        let commit: Vec<Changed> = (0..MAX_FILES_SHOWN + 3)
            .map(|i| changed('A', &format!("f{i}.txt")))
            .collect();

        let list = changed_list(&commit);

        assert!(list.starts_with("created f0.txt, "));
        assert!(list.ends_with(", and 3 more\n"));
    }

    #[test]
    fn file_names_cannot_bring_control_characters_into_the_prompt() {
        let list = changed_list(&[changed('D', "evil\u{1b}[2J\nname.txt")]);

        assert!(!list.trim_end().contains('\n'));
        assert!(!list.contains('\u{1b}'));
    }

    /// Writes `text` into `path` inside the repository, making folders.
    fn write(repo: &Repo, path: &str, text: &str) {
        let path = repo.root().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A committed step of `role` whose handoff lists `files`.
    fn committed_step(repo: &Repo, folder: &str, role: Role, files: &[FileChange]) -> Step {
        let dir = repo
            .root()
            .join(HARNESS_DIR)
            .join("runs/task-001/round-01")
            .join(folder);
        let handoff = crate::task::handoff::Handoff {
            schema_version: 1,
            task_id: "task-001".to_string(),
            round: 1,
            role,
            verdict: crate::task::handoff::Verdict::Approved,
            next_role: crate::task::handoff::NextStep::Done,
            summary: "Done.".to_string(),
            skills_used: vec![],
            files: files.to_vec(),
            issues: vec![],
            answer_to: None,
            board: vec![],
        };
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("handoff.json"), handoff.to_json().unwrap()).unwrap();
        repo.commit_all(folder).unwrap();
        Step {
            dir,
            handoff,
            notes: String::new(),
        }
    }

    #[test]
    fn the_facts_show_what_each_step_really_changed_and_what_its_handoff_hid() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        write(&repo, "README.md", "app\n");
        repo.commit_all("first").unwrap();
        // The Developer changes two files but lists only one, plus one it never made.
        write(&repo, "src/app.txt", "code");
        write(&repo, "src/backdoor.txt", "oops");
        let developer = committed_step(
            &repo,
            "01-developer",
            Role::Developer,
            &[
                listed("src/app.txt", FileAction::Created),
                listed("tests/app_test.txt", FileAction::Created),
            ],
        );
        let lisa = committed_step(&repo, "02-human", Role::Human, &[]);
        let not_committed = Step {
            dir: repo.root().join("missing"),
            ..developer.clone()
        };

        let facts = text(&repo, &[developer, lisa, not_committed]);

        assert_eq!(
            facts,
            "Facts from the harness (taken from git; no agent wrote them). \
             What each earlier step really changed:\n\
             - round 1, developer: created src/app.txt, created src/backdoor.txt\n\
             \x20 Its handoff does not mention these changed files: src/backdoor.txt\n\
             \x20 Its handoff lists these files, but the step did not change them: \
             tests/app_test.txt\n\
             - round 1, developer: no commit found\n\n"
        );
    }

    #[test]
    fn the_facts_point_at_a_test_the_step_switched_off() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        write(&repo, "tests/app.rs", "#[test]\nfn works() {}\n");
        repo.commit_all("first").unwrap();
        write(&repo, "tests/app.rs", "#[test]\n#[ignore]\nfn works() {}\n");
        let developer = committed_step(
            &repo,
            "01-developer",
            Role::Developer,
            &[listed("tests/app.rs", FileAction::Modified)],
        );

        let facts = text(&repo, &[developer]);

        assert!(facts.contains(
            "  Signs that it may have weakened the project's checks or left something \
             behind (look at each; it can be right, but it needs a reason):\n    \
             test skipped: tests/app.rs (1 line)\n"
        ));
    }

    #[test]
    fn another_repository_a_step_made_is_a_fact() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();
        write(&repo, "README.md", "app\n");
        repo.commit_all("first").unwrap();
        // A generator that ran `git init` in a new folder, as the skill warns.
        std::fs::create_dir(dir.path().join("app")).unwrap();
        let inner = Repo::init(&dir.path().join("app")).unwrap();
        write(&inner, "main.py", "print(1)\n");
        inner.commit_all("generated").unwrap();
        let developer = committed_step(&repo, "01-developer", Role::Developer, &[]);

        let facts = text(&repo, &[developer]);

        assert!(
            facts.contains("    another git repository added: app\n"),
            "{facts}"
        );
    }

    #[test]
    fn there_are_no_facts_before_the_first_step() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repo::init(dir.path()).unwrap();

        assert_eq!(text(&repo, &[]), "");
    }
}
