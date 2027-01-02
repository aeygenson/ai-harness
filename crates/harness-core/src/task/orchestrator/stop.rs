//! Why the run loop returned ([`StopReason`]) and the harness's own errors ([`RunError`]).

use std::path::PathBuf;

use crate::git::GitError;
use crate::task::branch::BranchError;
use crate::task::handoff::Role;
use crate::task::store::StoreError;
use crate::task::WaitReason;

/// Why `run` returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    /// The task is finished.
    Done,
    /// The task waits for the user, for the reason given.
    WaitingForHuman(WaitReason),
    /// The subscription's usage limit stopped this role; run again later.
    /// Its unfinished changes stay in the folder for the next run.
    UsageLimitReached(Role),
    /// The agent could not reach its model, also after the pauses in
    /// [`RECONNECT_PAUSES`](super::RECONNECT_PAUSES). The role's unfinished
    /// changes stay in the folder for the next run.
    Disconnected {
        /// The role whose agent lost the connection.
        role: Role,
        /// What the agent said, ready to show to the user.
        problem: String,
    },
    /// The model's server refused the agent's login; it is not tried again
    /// until the user signs in. The role's unfinished changes stay in the
    /// folder for the next run.
    SignInFailed {
        /// The role whose agent could not sign in.
        role: Role,
        /// What the agent said, ready to show to the user.
        problem: String,
    },
    /// The time limit (`agent_timeout_minutes`) stopped this role. Its
    /// unfinished changes stay in the folder for the next run; the user can raise
    /// the limit first.
    TimedOut(Role),
    /// The role did not produce an acceptable handoff after every attempt.
    RoleFailed {
        /// The role that failed.
        role: Role,
        /// Why the last attempt failed, ready to show to the user.
        problem: String,
    },
    /// [`MAX_STEPS_PER_RUN`](super::MAX_STEPS_PER_RUN) roles ran in this call;
    /// run again to continue.
    StepLimitReached,
    /// The project had uncommitted changes before a role started. The user commits
    /// or removes them, then runs again.
    DirtyWorkingTree(Vec<String>),
    /// The role changed files it may not touch. The changes are left in place,
    /// uncommitted, so the user can look at them.
    ForbiddenChanges {
        /// The role that made the changes.
        role: Role,
        /// The forbidden files, as paths inside the project.
        files: Vec<String>,
    },
    /// The role's change is too big to commit (see [`MAX_CHANGE_BYTES`](super::MAX_CHANGE_BYTES)):
    /// each entry is a file or folder and its size in bytes, `.` meaning the
    /// change as a whole. Everything is left in place, uncommitted, so the user
    /// can add it to `.gitignore` or delete it.
    TooLarge {
        /// The role that made the change.
        role: Role,
        /// Each too big file or folder with its size in bytes.
        files: Vec<(String, u64)>,
    },
    /// While the role was running, a git commit was made, the branch was
    /// switched, or a branch was made, moved or deleted. Agents must never do
    /// this, but the harness cannot tell who did it: the role, or someone else
    /// working in the same repository (the user's own git command, another program).
    AgentCommitted(Role),
    /// The agent changed files no role may change: agent instructions and
    /// settings (`CLAUDE.md`, `.claude/`, ...) or the harness's own files
    /// (`.harness/`). They are put back at once, so they never reach the next
    /// role; what the agent wrote is in `log`. Its other changes are left
    /// uncommitted for the user to look at.
    ProtectedFilesChanged {
        /// The role that made the changes.
        role: Role,
        /// The protected files it changed, as paths inside the project.
        files: Vec<String>,
        /// The failure log with what the agent wrote in them.
        log: PathBuf,
    },
    /// While the role was running, files `git status` does not show changed
    /// (see [`crate::task::tripwire`]): git's hooks or `info/` (put back at
    /// once) or files outside the project such as shell start-up files or the
    /// global git settings (left for the user to check, not put back). The role
    /// or someone else working in the repository or on the computer did it.
    HiddenChanges {
        /// The role that was running when the files changed.
        role: Role,
        /// Files in git's own folders, now as they were before the role.
        put_back: Vec<PathBuf>,
        /// Files outside the project that changed during the role.
        reported: Vec<PathBuf>,
        /// Files in git's own folders that changed and could not be put back
        /// (see [`crate::task::tripwire::Changes::not_put_back`]).
        not_put_back: Vec<PathBuf>,
        /// The repository's settings (`.git/config`) changed too and are
        /// now as before. (`false` also when they could not be put back:
        /// then `not_put_back` is not empty, and its message says to check
        /// `.git/config`.)
        config_put_back: bool,
        /// What git said about the commits and branches after the role.
        git: GitAfterRole,
    },
    /// While the role was running, the repository's settings (`.git/config`)
    /// changed, where a setting can make git run any command. The role or
    /// someone else working in the repository (for example `git push -u`) did
    /// it. The old settings are put back; the project's changes are left
    /// uncommitted for the user to look at.
    GitConfigChanged(Role),
}

/// What the harness learned about the commits and branches after a role
/// whose tripwire found changes ([`StopReason::HiddenChanges`]): that stop
/// reason must still tell the user about a commit or a broken git.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitAfterRole {
    /// The commits and branches are as before the role.
    Same,
    /// A commit appeared or the branches changed (see [`StopReason::AgentCommitted`]).
    Changed,
    /// Git was not run, because a file could not be put back and git might run it.
    NotChecked,
    /// Git could not run, with its error message: maybe a broken `~/.gitconfig`.
    Failed(String),
}

/// A real problem of the harness itself, not a mistake of an agent.
#[derive(Debug, thiserror::Error)]
pub enum RunError {
    /// Saving or reading the task's files failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// A git command failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// The task could not be put on its own branch.
    #[error(transparent)]
    Branch(#[from] BranchError),
    /// The user wanted to finish the task (or start a new round of it) while
    /// a role's unfinished work is still uncommitted in the folder; nothing
    /// is saved.
    #[error(
        "unfinished work of a stopped role is still in the folder ({}); continue that role, \
         or commit or remove the files, before finishing the task or sending the work back",
        files.join(", ")
    )]
    UnfinishedWork {
        /// The uncommitted files of the recorded unfinished work.
        files: Vec<String>,
    },
    /// The code cannot be restored to a step while the folder has uncommitted
    /// changes: they would be lost or mixed into the restored code.
    #[error(
        "the folder has uncommitted changes ({}); commit or remove them before restoring \
         the code to a step",
        files.join(", ")
    )]
    NotClean {
        /// The changed files, relative to the project.
        files: Vec<String>,
    },
    /// The user's decision was asked for a task that does not wait for them
    /// (it is running or done).
    #[error(
        "the task does not wait for you: it is running or done; stop it first \
         (harness stop) and try again"
    )]
    NotWaiting,
    /// A note for the working role was given for a task that is not with a
    /// role (it waits for the user, who decides with notes, or it is done).
    #[error(
        "the task is not with a role: it waits for your decision or is done; give your \
         notes with the decision (harness approve / reject) instead"
    )]
    NotWorking,
    /// A note for the working role was refused (empty or too long); the
    /// text says why.
    #[error("{0}")]
    BadNote(String),
    /// The step to restore the code to has no commit in this branch.
    #[error("step {step} is not in this branch's history; the code cannot be restored to it")]
    NoStepCommit {
        /// The step, for example `round-01/01-architect`.
        step: String,
    },
    /// Restoring the code would write over ignored files in the folder that
    /// the step's commit had in git (such as local settings).
    #[error(
        "restoring the code would write over files git ignores ({}); move them away or \
         commit them first",
        files.join(", ")
    )]
    IgnoredInTheWay {
        /// The ignored files, relative to the project.
        files: Vec<String>,
    },
    /// The project is a folder inside a larger git repository: restoring the
    /// code is only done for a project at the top of its own repository.
    #[error(
        "the project is a folder inside a larger git repository; the code is restored to a \
         step only in a project that is the top of its own repository"
    )]
    NotTopLevel,
    /// An unfinished task already has this text: a second one is not created.
    #[error(
        "{task} already has this text and is not done ({stage}); continue it or change the text"
    )]
    SameTask {
        /// The id of the unfinished task, for example `task-001`.
        task: String,
        /// Where that task is now, as text for the user.
        stage: String,
    },
}
