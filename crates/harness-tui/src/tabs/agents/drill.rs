//! «Fire drill» on the Agents tab: runs `harness drill` in the background and
//! shows its lines like an install's (see `harness_agents::drill`).

use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};

use super::tab::{Job, JobEvent, JobKind};
use crate::ui::message::Message;
use crate::App;

/// The name the drill's job shows.
const DRILL_NAME: &str = "harness drill";

/// Runs the drill and sends its lines; tests give a fake one.
pub type Driller = fn(&Sender<JobEvent>);

/// The real drill: this very program, started as `harness drill`. A program
/// of its own, because the drill needs an async runtime and starts the
/// harness again as its pretend agent.
pub fn run_drill(tx: &Sender<JobEvent>) {
    let _ = tx.send(JobEvent::Done(drill_lines(tx)));
}

/// Sends each line `harness drill` prints; `Err` when a brake failed.
fn drill_lines(tx: &Sender<JobEvent>) -> Result<(), String> {
    let program =
        std::env::current_exe().map_err(|e| format!("cannot find the harness's own file: {e}"))?;
    let mut child = Command::new(program)
        .arg("drill")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start harness drill: {e}"))?;
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = tx.send(JobEvent::Line(harness_core::text::safe(&line)));
        }
    }
    // The drill prints little on standard error: reading it after standard
    // output cannot fill the pipe and block the program.
    let mut errors = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut errors);
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        // The first line is the reason; a backtrace may follow it.
        let reason = errors.lines().next().unwrap_or("harness drill failed");
        Err(harness_core::text::safe(reason))
    }
}

impl App {
    /// «Fire drill»: runs it in the background; its lines come in `tick`
    /// like an install's. Nothing happens while another job runs.
    pub(crate) fn start_drill(&mut self) {
        if self.install_events.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let driller = self.driller;
        std::thread::spawn(move || driller(&tx));
        self.agents.job = Some(Job {
            name: DRILL_NAME,
            kind: JobKind::Drill,
            command: DRILL_NAME.to_string(),
            lines: Vec::new(),
            done: None,
        });
        self.install_events = Some(rx);
        self.message = Some(Message::info(self.tr.t("agents.drill_running")));
    }
}
