//! `harness eval ...`: plan an eval of a finished step (does a piece of
//! text make the role's work better?) and show its report. The runs come in
//! a later version; see `harness_core::eval`.

use std::path::Path;

use anyhow::Result;
use clap::Subcommand;
use harness_core::eval::{self, plan::Condition, PlanRequest};

use crate::open_repo;

/// The subcommands of `harness eval`.
#[derive(Subcommand)]
pub(crate) enum EvalCommand {
    /// Write the plan of a new eval of one finished step and commit it:
    /// `harness eval plan task-012 --step round-02/03-tester`. Edit
    /// .harness/evals/<id>/plan.toml before the first run if needed.
    Plan {
        /// The task the step comes from.
        task_id: String,
        /// The step to run again, as in the task folder: `round-02/03-tester`.
        #[arg(long)]
        step: String,
        /// The conditions to compare, from most text to least: `A,B,C`
        /// (A all text, B only the role's skill, C no skills).
        #[arg(long, value_delimiter = ',', value_parser = parse_condition)]
        conditions: Option<Vec<Condition>>,
        /// Runs per condition (2 to 10, default 3).
        #[arg(long)]
        replicates: Option<u32>,
    },
    /// Show an eval's runs, scores and result; without an id, list the evals.
    Show {
        /// The eval, for example `eval-001`.
        eval_id: Option<String>,
    },
}

/// Runs one `harness eval` subcommand in the project.
pub(crate) fn eval(project: &Path, command: EvalCommand) -> Result<()> {
    let repo = open_repo(project)?;
    match command {
        EvalCommand::Plan {
            task_id,
            step,
            conditions,
            replicates,
        } => {
            let request = PlanRequest {
                task: task_id,
                step,
                conditions,
                replicates,
            };
            let id = eval::create(&repo, &request)?;
            println!("Planned {id}: .harness/evals/{id}/plan.toml (committed).");
            println!("Edit it before the first run if needed; `harness eval show {id}` shows it.");
        }
        EvalCommand::Show { eval_id: Some(id) } => {
            print!("{}", eval::report(&repo, &id)?);
        }
        EvalCommand::Show { eval_id: None } => {
            let evals = eval::list(&repo);
            if evals.is_empty() {
                println!("No evals yet. Plan one with `harness eval plan <task> --step <step>`.");
            }
            for info in evals {
                println!("{}  {:<8}  {}", info.id, info.stage.as_str(), info.what);
            }
        }
    }
    Ok(())
}

/// `A`, `B` or `C` for `--conditions`.
fn parse_condition(text: &str) -> Result<Condition, String> {
    text.parse()
}
