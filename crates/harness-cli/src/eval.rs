//! `harness eval ...`: plan an eval of a finished step (does a piece of
//! text make the role's work better?), run it and show its report; see
//! `harness_core::eval`.

use std::io::Write as _;
use std::path::Path;

use anyhow::{anyhow, bail, Result};
use clap::Subcommand;

use harness_agents::eval::Agents;
use harness_core::eval::{self, plan::Condition, session, PlanRequest};
use harness_core::git::Repo;

use crate::open_repo;
use crate::tasks::until_stopped;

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
        /// (A all text, B only the role's skill, C no skills), or `A,D` to
        /// check the fact board (D is A without it).
        #[arg(long, value_delimiter = ',', value_parser = parse_condition)]
        conditions: Option<Vec<Condition>>,
        /// Runs per condition (2 to 10, default 3).
        #[arg(long)]
        replicates: Option<u32>,
    },
    /// Run the eval's runs that are not done yet, each in a fresh copy of
    /// the project, then save the scores and the report and commit them.
    Run {
        /// The eval, for example `eval-001`.
        eval_id: String,
        /// Check runs: a pretend agent repeats the step's verdict, the
        /// probes run, no judge. Free; shows that the eval works.
        #[arg(long)]
        mock: bool,
        /// Start real runs without asking first (they use the agents'
        /// subscriptions or paid API).
        #[arg(long)]
        yes: bool,
    },
    /// Show an eval's runs, scores and result; without an id, list the evals.
    Show {
        /// The eval, for example `eval-001`.
        eval_id: Option<String>,
    },
}

/// Runs one `harness eval` subcommand in the project.
pub(crate) async fn eval(project: &Path, command: EvalCommand) -> Result<()> {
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
        EvalCommand::Run { eval_id, mock, yes } => {
            let agents = if mock {
                Agents::Mock { judge: None }
            } else {
                if !yes && !confirm(&repo, &eval_id)? {
                    bail!("nothing was started");
                }
                Agents::Live
            };
            until_stopped(run(&repo, &eval_id, &agents)).await?;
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

/// The runs of `id`, one line per run, then the report.
async fn run(repo: &Repo, id: &str, agents: &Agents) -> Result<()> {
    match agents {
        Agents::Mock { .. } => println!("Check runs of {id} (pretend agent, no judge):"),
        Agents::Live => println!("Runs of {id}:"),
    }
    let report = harness_agents::eval::run(repo, id, agents, |line| println!("  {line}"))
        .await
        .map_err(|e| anyhow!(e))?;
    print!("\n{report}");
    Ok(())
}

/// Says what real runs of `id` will start and asks to type `yes`.
fn confirm(repo: &Repo, id: &str) -> Result<bool> {
    let session = session::begin(repo, id)?;
    let left = session.runs_left();
    let plan = &session.plan;
    println!(
        "This starts {left} runs of {} as the {} and {left} of {} as the judge, one after \
         another, on their subscriptions (or paid API, as for dsh). It can take hours, and the \
         project's tasks cannot run meanwhile.",
        plan.agent.as_str(),
        session.frozen.role,
        plan.judge.as_str()
    );
    print!("Type yes to start: ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(answer.trim().eq_ignore_ascii_case("yes"))
}

/// `A`, `B`, `C` or `D` for `--conditions`.
fn parse_condition(text: &str) -> Result<Condition, String> {
    text.parse()
}
