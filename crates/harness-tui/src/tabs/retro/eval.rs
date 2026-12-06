//! The Retro tab's «Check skills», «Run eval» and «Eval results»: plan an
//! eval of a finished step, run its check runs and read its report, as
//! `harness eval plan`, `harness eval run --mock` and `harness eval show` do.

use std::sync::mpsc::channel;

use harness_agents::eval::Agents;
use harness_core::eval::plan::Condition;
use harness_core::eval::{self, EvalInfo, PlanRequest};
use harness_core::git::Repo;

use super::tab::{Generating, RetroTab};
use crate::tabs::tasks::runner::{run_until_stopped, Background};
use crate::tabs::tasks::TasksTab;
use crate::ui::message::Message;
use crate::ui::Form;
use crate::{App, Purpose};

impl App {
    /// «Check skills»: a form for the task, the step, the conditions and the
    /// number of runs, unless roles are working.
    pub(super) fn ask_plan_eval(&mut self) {
        if self.tasks.as_ref().is_some_and(TasksTab::is_running) {
            self.message = Some(Message::error(self.tr.t("retro.tasks_running")));
            return;
        }
        let tr = &self.tr;
        self.form = Some((
            Purpose::PlanEval,
            Form::new(
                tr.t("retro.eval_title"),
                tr.t("retro.eval_text"),
                tr.t("retro.eval_ok"),
            )
            .field(tr.t("retro.eval_task"), "")
            .field(tr.t("retro.eval_step"), "")
            .field(tr.t("retro.eval_conditions"), "A,B,C")
            .field(tr.t("retro.eval_replicates"), "3"),
        ));
    }

    /// OK in «Generate» or one of the eval forms. Other forms do not come here.
    pub(crate) fn submit_retro(&mut self, purpose: &Purpose, form: &Form) -> Result<(), String> {
        match purpose {
            Purpose::GenerateRetro => {
                self.generate_retro(form.value(0));
                Ok(())
            }
            Purpose::PlanEval => self.plan_eval(form),
            Purpose::ShowEval => self.show_eval(form.value(0)),
            Purpose::RunEval => {
                // "yes" in English or in the user's language.
                let answer = form.value(1).trim().to_lowercase();
                let real = answer == "yes" || answer == self.tr.t("retro.eval_real_yes");
                self.run_eval(form.value(0), real);
                Ok(())
            }
            // The report is only read; OK closes it.
            _ => Ok(()),
        }
    }

    /// OK in «Check skills»: the plan is written and committed.
    fn plan_eval(&mut self, form: &Form) -> Result<(), String> {
        let conditions = form
            .value(2)
            .split(',')
            .filter(|c| !c.trim().is_empty())
            .map(str::parse::<Condition>)
            .collect::<Result<Vec<_>, _>>()?;
        let replicates = form
            .value(3)
            .trim()
            .parse::<u32>()
            .map_err(|_not_a_number| self.tr.t("retro.eval_bad_replicates").to_string())?;
        let request = PlanRequest {
            task: form.value(0).trim().to_string(),
            step: form.value(1).trim().to_string(),
            conditions: Some(conditions),
            replicates: Some(replicates),
        };
        let repo = self.project_repo()?;
        let id = eval::create(&repo, &request).map_err(|e| e.to_string())?;
        self.message = Some(Message::info(
            self.tr.f("retro.eval_planned", &[("id", &id)]),
        ));
        Ok(())
    }

    /// «Eval results»: a form that lists the evals, with the newest filled in.
    pub(super) fn ask_show_eval(&mut self, evals: &[EvalInfo]) {
        let tr = &self.tr;
        let list: Vec<String> = evals
            .iter()
            .map(|info| format!("{}  {}  {}", info.id, info.stage.as_str(), info.what))
            .collect();
        let newest = evals.last().map_or("", |info| info.id.as_str());
        self.form = Some((
            Purpose::ShowEval,
            Form::new(
                tr.t("retro.evals_title"),
                &tr.f("retro.evals_text", &[("list", &list.join("\n"))]),
                tr.t("retro.evals_ok"),
            )
            .field(tr.t("retro.eval_id"), newest),
        ));
    }

    /// OK in «Eval results»: the report opens in a window of its own.
    fn show_eval(&mut self, id: &str) -> Result<(), String> {
        let id = id.trim();
        let repo = self.project_repo()?;
        let text = eval::report(&repo, id).map_err(|e| e.to_string())?;
        let tr = &self.tr;
        self.form = Some((
            Purpose::EvalReport,
            Form::new(
                &tr.f("retro.report_title", &[("id", &id)]),
                &text,
                tr.t("retro.report_ok"),
            ),
        ));
        Ok(())
    }

    /// «Run eval»: a form that lists the evals waiting for runs, with the
    /// newest filled in.
    pub(super) fn ask_run_eval(&mut self, evals: &[EvalInfo]) {
        let tr = &self.tr;
        let list: Vec<String> = evals
            .iter()
            .map(|info| format!("{}  {}  {}", info.id, info.stage.as_str(), info.what))
            .collect();
        let newest = evals.last().map_or("", |info| info.id.as_str());
        self.form = Some((
            Purpose::RunEval,
            Form::new(
                tr.t("retro.run_eval_title"),
                &tr.f("retro.run_eval_text", &[("list", &list.join("\n"))]),
                tr.t("retro.run_eval_ok"),
            )
            .field(tr.t("retro.eval_id"), newest)
            .field(tr.t("retro.eval_real"), tr.t("retro.eval_real_no")),
        ));
    }

    /// OK in «Run eval»: the runs (`real`: with the real agents and the
    /// judge) start in the background, unless roles are working (the eval
    /// commits in the project, as they do).
    fn run_eval(&mut self, id: &str, real: bool) {
        if self.tasks.as_ref().is_some_and(TasksTab::is_running) {
            self.message = Some(Message::error(self.tr.t("retro.tasks_running")));
            return;
        }
        if let Some(retro) = &mut self.retro {
            if retro.is_generating() {
                return;
            }
            let agents = if real {
                Agents::Live
            } else {
                Agents::Mock { judge: None }
            };
            retro.run_eval(id.trim(), agents);
            self.message = Some(Message::info(self.tr.t("retro.eval_started")));
        }
    }

    /// The open project as a git repository.
    fn project_repo(&self) -> Result<Repo, String> {
        let root = self
            .project
            .as_ref()
            .ok_or_else(|| self.tr.t("retro.allow_no_project").to_string())?;
        Repo::open(root).map_err(|e| e.to_string())
    }
}

impl RetroTab {
    /// Starts the runs of the eval `id` in the background; each run's line
    /// goes to the live log, and `tick` reports the end.
    pub(super) fn run_eval(&mut self, id: &str, agents: Agents) {
        let (log, log_rx) = channel();
        let (done, done_rx) = channel();
        let (root, id_for_runs) = (self.root.clone(), id.to_string());
        let background = Background::start(move |stop| {
            let runs = async {
                let repo = Repo::open(&root).map_err(|e| e.to_string())?;
                harness_agents::eval::run(&repo, &id_for_runs, &agents, |line| {
                    let _ = log.send(line.to_string());
                })
                .await
            };
            let result = run_until_stopped(runs, stop).and_then(|result| result);
            let _ = done.send(result);
        });
        self.log.clear();
        self.scroll = 0;
        self.generating = Some(Generating {
            log: log_rx,
            done: done_rx,
            eval: Some(id.to_string()),
            _background: background,
        });
    }
}
