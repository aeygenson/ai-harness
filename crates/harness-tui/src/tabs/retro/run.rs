//! Generating a retrospective in the background and taking its result.

use std::path::Path;
use std::sync::mpsc::channel;

use tokio::sync::oneshot;

use harness_agents::process;
use harness_core::config::Config;
use harness_core::git::{Repo, HARNESS_DIR};
use harness_core::retro::ops::{self};
use harness_core::retro::suggest::{self};

use super::tab::RetroBuilder;
use super::tab::{Focus, Generating, RetroTab};
use crate::tabs::tasks::agent_output::readable;
use crate::tabs::tasks::live_log::push_line;
use crate::tabs::tasks::runner::{run_until_stopped, Background};
use crate::ui::i18n::I18n;
use crate::ui::message::Message;

impl RetroTab {
    /// Starts «Generate» in the background; the agent writes in `language`.
    pub fn generate(&mut self, builder: RetroBuilder, language: &str, task: Option<&str>) {
        if self.generating.is_some() {
            return;
        }
        let (log, log_rx) = channel();
        let (done, done_rx) = channel();
        let (root, language) = (self.root.clone(), language.to_string());
        let task = task.map(str::to_string);
        let background = Background::start(move |stop| {
            process::set_live_log(Some(log));
            let result = generate(&root, builder, &language, task.as_deref(), stop);
            process::set_live_log(None);
            let _ = done.send(result);
        });
        self.log.clear();
        self.scroll = 0;
        self.generating = Some(Generating {
            log: log_rx,
            done: done_rx,
            eval: None,
            _background: background,
        });
    }

    /// Takes what the agent printed; once it is done, the message to show.
    pub fn tick(&mut self, tr: &I18n) -> Option<Message> {
        let generating = self.generating.as_ref()?;
        for line in generating.log.try_iter() {
            if let Some(line) = readable(&line) {
                push_line(&mut self.log, line);
            }
        }
        let result = match generating.done.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err(tr.t("errors.retro_stopped").to_string())
            }
        };
        let eval = self.generating.take().and_then(|g| g.eval);
        if let Some(id) = eval {
            return Some(match result {
                Ok(_) => Message::info(tr.f("retro.eval_ran", &[("id", &id)])),
                Err(error) => {
                    Message::error(tr.f("retro.eval_failed", &[("id", &id), ("error", &error)]))
                }
            });
        }
        self.reload();
        // The newest one is shown, whether the agent managed or not.
        if let Some(newest) = self.list.first().map(|r| r.number.clone()) {
            self.select_number(&newest);
        }
        self.focus = Focus::Retros;
        Some(match result {
            Ok(number) => Message::info(tr.f("retro.generated", &[("number", &number)])),
            Err(error) => Message::error(tr.f("retro.failed", &[("error", &error)])),
        })
    }
}

/// «Generate»: the statistics of every task (or only of `task`), then the
/// agent's lessons and proposals. Returns the number of the new retrospective.
pub(super) fn generate(
    root: &Path,
    builder: RetroBuilder,
    language: &str,
    task: Option<&str>,
    stop: oneshot::Receiver<()>,
) -> Result<String, String> {
    let repo = Repo::open(root).map_err(|e| e.to_string())?;
    let config = Config::load(&root.join(HARNESS_DIR)).map_err(|e| e.to_string())?;
    // Everything the agent needs is checked before anything is saved.
    ops::check_clean(&repo).map_err(|e| e.to_string())?;
    let agent = builder(&config).map_err(|e| e.to_string())?;
    let (dir, stats) = ops::save_stats(&repo, task, Some(&config)).map_err(|e| e.to_string())?;
    let number = dir
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    run_until_stopped(
        suggest::suggest(
            &repo,
            &dir,
            suggest::RetroInput {
                stats: &stats,
                config: &config,
                language,
            },
            &agent,
        ),
        stop,
    )?
    .map_err(|e| e.to_string())?;
    Ok(number)
}
