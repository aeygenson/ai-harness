//! What every console agent adapter shares: a clean environment, starting the
//! program with the prompt on standard input, the time-out, the user's «Stop
//! now», and the log.

use std::io::ErrorKind;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use harness_core::secret;
use harness_core::task::agent::{AgentOutcome, RunEnd};
use harness_core::task::stop_request::StopRequest;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};

mod live_log;
mod talk;
mod time_limit;

use live_log::send_live;
pub use live_log::{note_live, set_live_log};
pub use talk::{run_talking, AgentLines, AgentStdin};
use time_limit::time_limit_passed;

/// `program`, started in the project folder with an empty environment plus
/// the whitelist. Each adapter adds its own variables and flags.
pub fn base_command(program: &Path, project_dir: &Path) -> Command {
    let mut command = Command::new(harness_platform::program::resolve(program));
    // The whitelist (`harness_platform::env`): nothing that holds a secret.
    command
        .current_dir(project_dir)
        .env_clear()
        .envs(harness_platform::env::inherited_values());
    command
}

/// Starts `command`. A program file that another thread has just written can
/// be «busy» for a moment (`ETXTBSY` on Linux and macOS, seen when tests write fake
/// programs in parallel); that is tried again a few times.
pub fn spawn(command: &mut Command) -> std::io::Result<std::process::Child> {
    let mut tries = 0;
    loop {
        match command.spawn() {
            Err(e) if e.kind() == ErrorKind::ExecutableFileBusy && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

/// What a finished agent printed.
#[derive(Debug)]
pub struct Finished {
    /// Everything the agent printed to standard output.
    pub stdout: String,
    /// Everything the agent printed to standard error.
    pub stderr: String,
    /// How the agent's process ended (its exit code).
    pub status: ExitStatus,
}

/// How [`run`] starts its message when the time limit stopped the agent;
/// [`failed`] reads it to report [`RunEnd::TimedOut`].
pub(crate) const TIMED_OUT: &str = "timed out after";

/// How [`run`] starts its message when the user pressed «Stop now»; [`failed`]
/// reads it to report [`RunEnd::StoppedByUser`].
pub(crate) const STOPPED_BY_USER: &str = "stopped by the user";

/// How often [`run`] looks whether the user pressed «Stop now». The button is
/// pressed in another thread; looking five times a second is quick enough
/// for a person and costs nothing next to an agent's work.
const STOP_CHECK_PAUSE: Duration = Duration::from_millis(200);

/// Starts the command, writes `prompt` to its standard input and waits at most
/// `timeout`, or until the user presses «Stop now» (`stop`). Each line the agent
/// prints also goes to the live log (see [`set_live_log`]), with `secrets`
/// hidden. `Err` holds a short explanation for the user.
///
/// The agent runs in its own process group and with a mark in its
/// environment (`harness_platform::run_mark`). When it ends, times out, is
/// stopped by the user, or the harness stops waiting (Ctrl+C), everything it
/// started is stopped too: a test run, a build or a server it left in the
/// background, even in another process group. Windows finds only what is
/// still linked to the agent.
pub async fn run(
    command: Command,
    prompt: &str,
    timeout: Duration,
    secrets: &[&str],
    stop: &StopRequest,
) -> Result<Finished, String> {
    let (mut child, tree) = start(command, stop)?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    // The prompt is written, both streams are read and the agent is awaited
    // all at the same time, and all inside the time limit: an agent that never
    // reads a long prompt cannot block the harness.
    let work = async {
        let ((), stdout, stderr, status) = tokio::join!(
            write_prompt(stdin, prompt),
            read_lines(stdout, secrets),
            read_lines(stderr, secrets),
            async {
                let status = child.wait().await;
                // Something the agent left in the background may still hold
                // its output open; stopping it lets the reading above finish.
                if let Some(tree) = &tree {
                    tree.stop();
                }
                status
            }
        );
        Ok::<_, std::io::Error>((stdout?, stderr?, status?))
    };
    // `select!` waits for whichever comes first and drops the other. When
    // «Stop now» comes first, `work` is dropped half-way; leaving this
    // function then drops `tree`, which stops the agent with everything it
    // started, exactly as after the time limit.
    let waited = tokio::select! {
        waited = work => waited,
        () = time_limit_passed(timeout) => {
            return Err(format!(
                "{TIMED_OUT} {} s; the agent was stopped",
                timeout.as_secs()
            ));
        }
        () = stop_now_pressed(stop) => {
            return Err(format!("{STOPPED_BY_USER}; the agent was stopped"));
        }
    };
    match waited {
        Ok((stdout, stderr, status)) => Ok(Finished {
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            status,
        }),
        Err(e) => Err(format!("error while waiting for the agent: {e}")),
    }
}

/// Starts `command` in its own process group, with the run mark and all
/// three streams piped (see [`run`]). Fails at once, without starting it,
/// when the user already pressed «Stop now». The returned tree stops the
/// agent and everything it started when it is dropped.
fn start(
    mut command: Command,
    stop: &StopRequest,
) -> Result<(tokio::process::Child, Option<ProcessTree>), String> {
    let program = command.get_program().to_string_lossy().into_owned();
    // Pressed before the agent started (between two attempts): no need to start it.
    if stop.now() {
        return Err(format!("{STOPPED_BY_USER} before the agent started"));
    }
    harness_platform::process::own_group(&mut command);
    // Some agents (Codex) move their commands to process groups of their
    // own; the mark still finds them (see `harness_platform::run_mark`).
    let mark = harness_platform::run_mark::new_mark();
    harness_platform::run_mark::mark(&mut command, &mark);
    let mut command = tokio::process::Command::from(command);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // A safety net: the agent itself is killed even if the tree kill fails.
        .kill_on_drop(true);
    let child = command
        .spawn()
        .map_err(|e| format!("cannot start {program}: {e}"))?;
    // From here on, dropping the tree stops the whole tree.
    let tree = child.id().map(|pid| ProcessTree {
        pid,
        mark,
        stopped: AtomicBool::new(false),
    });
    Ok((child, tree))
}

/// Ends once the user has pressed «Stop now». The request is a plain shared
/// value (it lives in `harness-core`, which has no `tokio`), so it is looked
/// at again every [`STOP_CHECK_PAUSE`].
async fn stop_now_pressed(stop: &StopRequest) {
    while !stop.now() {
        tokio::time::sleep(STOP_CHECK_PAUSE).await;
    }
}

/// A running agent: its process group and the mark of everything it started.
/// Dropping it stops them all, so they are stopped on every way out of
/// [`run`], including when the caller stops waiting (the future is dropped).
struct ProcessTree {
    /// The agent's process id (on Linux and macOS also its process group).
    pid: u32,
    /// The mark in the environment of every process the agent started.
    mark: String,
    /// The group was already stopped: by a second time its id may belong to
    /// another program.
    stopped: AtomicBool,
}

impl ProcessTree {
    fn stop(&self) {
        // An atomic flag can be changed through a shared `&self` (the tree
        // is borrowed by the waiting code and dropped at the end) and still
        // lets the future move between threads.
        if !self.stopped.swap(true, Ordering::Relaxed) {
            harness_platform::process::kill_tree_of(self.pid);
        }
        // The mark is looked for every time: a second look catches what the
        // first missed, and it never hits a process without the mark.
        harness_platform::run_mark::kill_marked(&self.mark);
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Writes the prompt and closes standard input, so the agent knows it is all.
async fn write_prompt(stdin: Option<tokio::process::ChildStdin>, prompt: &str) {
    if let Some(mut stdin) = stdin {
        // An agent may exit without reading everything; that is not our problem.
        let _ = stdin.write_all(prompt.as_bytes()).await;
        // `stdin` is dropped here, which closes the pipe.
    }
}

/// Everything `stream` gives, sending each line to the live log on the way.
async fn read_lines<R: AsyncRead + Unpin>(
    stream: Option<R>,
    secrets: &[&str],
) -> std::io::Result<Vec<u8>> {
    let Some(stream) = stream else {
        return Ok(Vec::new());
    };
    let mut reader = BufReader::new(stream);
    let mut all = Vec::new();
    loop {
        let start = all.len();
        if reader.read_until(b'\n', &mut all).await? == 0 {
            return Ok(all);
        }
        send_live(&all[start..], secrets);
    }
}

/// Adds the agent's output to the log.
pub fn append_output(log: &mut String, finished: &Finished) {
    log.push_str(&finished.stdout);
    if !finished.stderr.trim().is_empty() {
        log.push_str("\n--- stderr ---\n");
        log.push_str(&finished.stderr);
    }
}

/// Replaces every secret the agent was given with `***` in what it printed.
/// Its output becomes `agent.log`, which is committed to git, and an MCP tool
/// may echo a key back (a tool that prints its environment does exactly that).
pub fn hide_secrets<'a>(
    mut result: Result<Finished, String>,
    secrets: impl IntoIterator<Item = &'a str>,
) -> Result<Finished, String> {
    let secrets: Vec<&str> = secrets.into_iter().collect();
    match &mut result {
        Ok(finished) => {
            finished.stdout = secret::hide(&finished.stdout, &secrets);
            finished.stderr = secret::hide(&finished.stderr, &secrets);
        }
        Err(message) => *message = secret::hide(message, &secrets),
    }
    result
}

/// Adds `message` to the log too, and returns a failed outcome.
pub fn failed(mut log: String, message: String) -> AgentOutcome {
    log.push_str(&message);
    log.push('\n');
    // [`run`] reports its time limit and the user's «Stop now» as text, like
    // every other error; the words it starts with tell them apart.
    let end = if message.starts_with(TIMED_OUT) {
        RunEnd::TimedOut(message)
    } else if message.starts_with(STOPPED_BY_USER) {
        RunEnd::StoppedByUser
    } else {
        RunEnd::Failed(message)
    };
    AgentOutcome { end, log }
}

/// How a run that finished turned out. `done` says the agent did its work;
/// otherwise `message` says why not, and a used-up subscription (seen in
/// `message` or `stderr`) pauses the task instead of failing the role.
pub fn run_end(done: bool, message: String, stderr: &str) -> RunEnd {
    if done {
        RunEnd::Succeeded
    } else if looks_like_usage_limit(&format!("{message}\n{stderr}")) {
        RunEnd::UsageLimit
    } else {
        RunEnd::Failed(message)
    }
}

/// Agents report a used-up subscription only as text, so we look for the usual
/// phrases. Pausing by mistake is harmless: the user just runs again.
pub fn looks_like_usage_limit(text: &str) -> bool {
    let text = text.to_lowercase();
    [
        "usage limit",
        "hit your limit",
        "limit reached",
        "rate limit",
        // Google: "You have exhausted your daily quota", RESOURCE_EXHAUSTED.
        "exhausted your",
        "resource_exhausted",
    ]
    .iter()
    .any(|phrase| text.contains(phrase))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_limit_is_reported_apart_from_other_failures() {
        let timed_out = failed(
            String::new(),
            format!("{TIMED_OUT} 60 s; the agent was stopped"),
        );
        let crashed = failed(
            String::new(),
            "error while waiting for the agent: gone".into(),
        );
        let stopped = failed(
            String::new(),
            format!("{STOPPED_BY_USER}; the agent was stopped"),
        );

        assert!(matches!(timed_out.end, RunEnd::TimedOut(_)));
        assert!(matches!(crashed.end, RunEnd::Failed(_)));
        assert_eq!(stopped.end, RunEnd::StoppedByUser);
        assert!(stopped.log.contains("the agent was stopped"));
        assert!(timed_out.log.contains("60 s"));
    }

    #[test]
    fn usage_limit_phrases_are_recognised() {
        assert!(looks_like_usage_limit(
            "Claude AI usage limit reached|1759000000"
        ));
        assert!(looks_like_usage_limit("You've hit your limit · resets 5pm"));
        assert!(looks_like_usage_limit(
            "AGY_ERROR: {\"status\":\"RESOURCE_EXHAUSTED\"}"
        ));
        assert!(!looks_like_usage_limit("All tests pass."));
    }

    /// Puts a fake agent doing what `script` says into `dir`.
    fn fake_agent(dir: &Path, script: &str) -> Command {
        Command::new(harness_fake::install(dir, "agent", script))
    }

    #[tokio::test]
    async fn lines_reach_the_live_log_with_secrets_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let (sink, lines) = std::sync::mpsc::channel();
        set_live_log(Some(sink));
        let command = fake_agent(
            dir.path(),
            "read-stdin\nprint live-test ${stdin} key-12345678\neprint live-test err\n",
        );
        let finished = run(
            command,
            "hello\n",
            Duration::from_secs(10),
            &["key-12345678"],
            &StopRequest::new(),
        )
        .await
        .unwrap();
        set_live_log(None);

        // The whole output is still returned; hiding it is `hide_secrets`' job.
        assert_eq!(finished.stdout, "live-test hello key-12345678\n");
        assert_eq!(finished.stderr, "live-test err\n");
        // Other tests may run agents at the same time; keep only ours.
        let mut ours: Vec<String> = lines
            .try_iter()
            .filter(|l: &String| l.starts_with("live-test"))
            .collect();
        ours.sort();
        assert_eq!(ours, ["live-test err", "live-test hello ***"]);
    }

    /// Is the process with the id written in `pid_file` still running? A
    /// stopped process can take a moment to disappear, so this waits a little.
    fn still_running(pid_file: &Path) -> bool {
        let pid = std::fs::read_to_string(pid_file).unwrap();
        let pid = pid.trim();
        for _ in 0..40 {
            if !is_running(pid) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }

    /// Asks the system once whether process `pid` runs.
    fn is_running(pid: &str) -> bool {
        if cfg!(windows) {
            // `tasklist` lists the process when it runs, else an "INFO" line.
            let filter = format!("PID eq {pid}");
            let output = Command::new("tasklist")
                .args(["/FI", &filter, "/NH"])
                .output()
                .unwrap();
            String::from_utf8_lossy(&output.stdout).contains(pid)
        } else {
            // A stopped process nobody has reaped yet (state `Z`, left when
            // its parent is gone) no longer runs.
            let output = Command::new("ps")
                .args(["-o", "stat=", "-p", pid])
                .output()
                .unwrap();
            let state = String::from_utf8_lossy(&output.stdout);
            !state.trim().is_empty() && !state.trim().starts_with('Z')
        }
    }

    /// An agent that starts a sleeping helper (like `sleep 30 &`), writes its
    /// id into `pid_file`, then runs the `then` line of the fake's script.
    fn agent_with_a_helper(dir: &Path, pid_file: &Path, then: &str) -> Command {
        let script = format!("spawn-sleep 30 {}\n{then}\n", pid_file.display());
        fake_agent(dir, &script)
    }

    // Windows `taskkill /T` only finds processes whose parent still runs (see
    // `harness_platform::process::kill_tree_of`), so there a helper left by a
    // finished agent keeps running.
    #[cfg(unix)]
    #[tokio::test]
    async fn what_a_finished_agent_left_running_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let command = agent_with_a_helper(dir.path(), &pid_file, "print done");
        let start = std::time::Instant::now();

        // The helper keeps the agent's output open; without stopping it the
        // reading would wait for the whole time limit.
        let finished = run(
            command,
            "",
            Duration::from_secs(20),
            &[],
            &StopRequest::new(),
        )
        .await
        .unwrap();

        assert_eq!(finished.stdout, "done\n");
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(!still_running(&pid_file));
    }

    // Not on Windows: there `harness_platform::run_mark` finds nothing yet.
    #[cfg(unix)]
    #[tokio::test]
    async fn what_an_agent_left_in_a_group_of_its_own_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        // Like Codex: the helper moves to a process group of its own, so
        // stopping the agent's group alone would miss it.
        let script = format!("spawn-sleep-alone 30 {}\nprint done\n", pid_file.display());
        let command = fake_agent(dir.path(), &script);

        let finished = run(
            command,
            "",
            Duration::from_secs(20),
            &[],
            &StopRequest::new(),
        )
        .await
        .unwrap();

        assert_eq!(finished.stdout, "done\n");
        assert!(!still_running(&pid_file));
    }

    #[tokio::test]
    async fn a_slow_agent_is_stopped_with_everything_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let command = agent_with_a_helper(dir.path(), &pid_file, "wait");

        let error = run(
            command,
            "",
            Duration::from_millis(500),
            &[],
            &StopRequest::new(),
        )
        .await
        .unwrap_err();

        assert!(error.contains("timed out"), "{error}");
        assert!(!still_running(&pid_file));
    }

    #[tokio::test]
    async fn when_the_harness_stops_waiting_the_agent_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let command = agent_with_a_helper(dir.path(), &pid_file, "wait");

        // Like Ctrl+C in the command line: the run is dropped half-way.
        let stop = StopRequest::new();
        tokio::select! {
            _ = run(command, "", Duration::from_secs(20), &[], &stop) => panic!("ended by itself"),
            () = tokio::time::sleep(Duration::from_millis(500)) => {}
        }

        assert!(!still_running(&pid_file));
    }

    #[tokio::test]
    async fn stop_now_stops_the_agent_with_everything_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        // An agent that would work for a long time, with a helper of its own.
        let command = agent_with_a_helper(dir.path(), &pid_file, "wait");
        let stop = StopRequest::new();
        let button = stop.clone();
        let watched = pid_file.clone();
        // The user presses «Stop now» from another thread, like the TUI does,
        // once the helper runs.
        let lisa = std::thread::spawn(move || {
            while std::fs::read_to_string(&watched).map_or(true, |pid| pid.trim().is_empty()) {
                std::thread::sleep(Duration::from_millis(20));
            }
            button.stop_now();
        });
        let start = std::time::Instant::now();

        let error = run(command, "", Duration::from_mins(1), &[], &stop)
            .await
            .unwrap_err();
        lisa.join().unwrap();

        assert!(error.starts_with(STOPPED_BY_USER), "{error}");
        assert_eq!(failed(String::new(), error).end, RunEnd::StoppedByUser);
        assert!(start.elapsed() < Duration::from_secs(20));
        assert!(!still_running(&pid_file));
    }

    #[tokio::test]
    async fn an_agent_is_not_started_after_stop_now() {
        let dir = tempfile::tempdir().unwrap();
        let started = dir.path().join("started");
        let script = format!("save-text {} yes\n", started.display());
        let stop = StopRequest::new();
        stop.stop_now();

        let error = run(
            fake_agent(dir.path(), &script),
            "",
            Duration::from_secs(10),
            &[],
            &stop,
        )
        .await
        .unwrap_err();

        assert!(error.starts_with(STOPPED_BY_USER), "{error}");
        assert!(!started.exists());
    }

    #[tokio::test]
    async fn a_long_prompt_the_agent_never_reads_does_not_block() {
        let dir = tempfile::tempdir().unwrap();
        let command = fake_agent(dir.path(), "sleep 30\n");
        // Far more than a pipe holds (64 KB on Linux).
        let prompt = "x".repeat(1_000_000);
        let start = std::time::Instant::now();

        let error = run(
            command,
            &prompt,
            Duration::from_millis(300),
            &[],
            &StopRequest::new(),
        )
        .await
        .unwrap_err();

        assert!(error.contains("timed out"), "{error}");
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[tokio::test]
    async fn a_slow_agent_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let command = fake_agent(dir.path(), "sleep 5\n");
        let error = run(
            command,
            "",
            Duration::from_millis(200),
            &[],
            &StopRequest::new(),
        )
        .await
        .unwrap_err();
        assert!(error.contains("timed out"), "{error}");
    }
}
