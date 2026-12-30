//! `report.md`: an eval's runs, their scores and what the rule says.

use std::fmt::Write as _;

use super::plan::{Condition, Plan};
use super::rule::{self, Comparison, Outcome, Scores};
use super::session::NO_JUDGE;
use super::state::EvalState;

/// The report of the eval `id`. `plan_unchanged` is false when `plan.toml`
/// was edited after the eval was planned; the report then says so.
pub fn markdown(
    id: &str,
    plan: &Plan,
    state: &EvalState,
    scores: Option<&Scores>,
    plan_unchanged: bool,
) -> String {
    let conditions: Vec<&str> = plan.conditions.iter().map(|c| c.as_str()).collect();
    let mut text = format!(
        "# Eval {id}: {} {}\n\n\
         Role's agent {}, judge {}. Conditions {}, {} runs each. State: {}.\n\n",
        plan.task,
        plan.step,
        plan.agent.as_str(),
        plan.judge.as_str(),
        conditions.join(", "),
        plan.replicates,
        state.state.as_str(),
    );
    if !plan_unchanged {
        text.push_str(
            "**plan.toml changed after the eval was planned.** That is fine before the \
             first run; after it, the runs no longer match the plan.\n\n",
        );
    }
    if state.runs.is_empty() {
        let _ = writeln!(
            text,
            "No runs yet ({} planned). Fill in `probe_command` in plan.toml and put the \
             hidden tests in `{}` before the runs start.",
            state.order.len(),
            plan.probes
        );
        return text;
    }
    text.push_str(&runs_table(state, scores));
    let mock = scores.is_some_and(|s| {
        !s.scores.is_empty() && s.scores.iter().all(|score| score.judge_reason == NO_JUDGE)
    });
    if mock {
        text.push_str(
            "\nCheck runs (--mock): a pretend agent repeated the step's verdict and no \
             judge ran, so only the probes scored. This checks the eval, not the text.\n",
        );
    }
    text.push_str("\n## Result\n\n");
    let empty = Vec::new();
    let found = rule::compare(
        &plan.conditions,
        plan.replicates,
        &state.runs,
        scores.map_or(&empty, |s| &s.scores),
        &plan.rule,
    );
    for comparison in &found {
        text.push_str(&comparison_line(comparison, plan.rule.min_gain));
    }
    text
}

/// One row per run: label, condition, status, total score and tokens.
fn runs_table(state: &EvalState, scores: Option<&Scores>) -> String {
    let mut text =
        "## Runs\n\n| Run | Condition | Status | Score | Tokens |\n|---|---|---|---:|---:|\n"
            .to_string();
    for run in &state.runs {
        let score = scores
            .and_then(|s| s.scores.iter().find(|score| score.label == run.label))
            .map_or_else(|| "-".to_string(), |score| format!("{:.1}", score.total));
        let status = match (&run.why, run.valid) {
            (Some(why), _) => format!("{}, not counted: {why}", run.status),
            (None, false) => format!("{}, not counted", run.status),
            (None, true) => run.status.clone(),
        };
        let tokens = run
            .tokens
            .map_or_else(|| "-".to_string(), |tokens| tokens.to_string());
        let _ = writeln!(
            text,
            "| {} | {} | {status} | {score} | {tokens} |",
            run.label, run.condition
        );
    }
    text
}

/// `- A against B: median 7.5 against 6.0: unclear, run 5 of each.`
fn comparison_line(comparison: &Comparison, min_gain: f64) -> String {
    let median = |value: Option<f64>| value.map_or_else(|| "-".to_string(), |v| format!("{v:.1}"));
    let board = comparison.smaller == Condition::D;
    let what = match comparison.outcome {
        Outcome::Keep if board => "keep the fact board: it earns its place".to_string(),
        Outcome::Keep => "keep the extra text: it earns its place".to_string(),
        Outcome::Remove if board => "leave the fact board off: it does no better".to_string(),
        Outcome::Remove => "remove the extra text: it does no better".to_string(),
        Outcome::Unclear => {
            format!("unclear: better by less than {min_gain:.1} points; run 5 of each to tell")
        }
        Outcome::NotEnoughRuns => "not enough valid, scored runs yet".to_string(),
    };
    let tokens = match (comparison.bigger_tokens, comparison.smaller_tokens) {
        (Some(bigger), Some(smaller)) => {
            format!(" Median tokens {bigger} against {smaller}.")
        }
        _ => String::new(),
    };
    format!(
        "- {} against {}: median {} against {}: {what}.{tokens}\n",
        comparison.bigger,
        comparison.smaller,
        median(comparison.bigger_median),
        median(comparison.smaller_median)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AgentKind;
    use crate::eval::rule::Score;
    use crate::eval::state::RunRecord;

    fn plan() -> Plan {
        let mut plan = Plan::new(
            "task-012",
            "round-02/03-tester",
            AgentKind::Claude,
            AgentKind::Codex,
        );
        plan.conditions = vec![Condition::A, Condition::C];
        plan.replicates = 2;
        plan
    }

    #[test]
    fn a_planned_eval_says_what_to_do_before_the_runs() {
        let plan = plan();
        let state = EvalState::new(&plan, "text", "eval-001");

        let text = markdown("eval-001", &plan, &state, None, true);

        assert!(
            text.starts_with("# Eval eval-001: task-012 round-02/03-tester\n"),
            "{text}"
        );
        assert!(text.contains("No runs yet (4 planned)"), "{text}");
        assert!(!text.contains("changed after"), "{text}");
    }

    #[test]
    fn scored_runs_give_a_table_and_the_rule_says_its_word() {
        let plan = plan();
        let mut state = EvalState::new(&plan, "text", "eval-001");
        state.runs = ["A", "A", "C", "C"]
            .iter()
            .enumerate()
            .map(|(i, c)| RunRecord {
                label: format!("R{}", i + 1),
                condition: c.parse().unwrap(),
                status: "done".into(),
                valid: true,
                why: None,
                hard_failed: false,
                tokens: None,
            })
            .collect();
        let scores = Scores {
            schema_version: 1,
            scores: [9.0, 8.0, 4.0, 5.0]
                .iter()
                .enumerate()
                .map(|(i, total)| Score {
                    label: format!("R{}", i + 1),
                    probes: 0.0,
                    judge: 0.0,
                    total: *total,
                    judge_reason: String::new(),
                })
                .collect(),
        };

        let text = markdown("eval-001", &plan, &state, Some(&scores), false);

        assert!(text.contains("| R3 | C | done | 4.0 | - |"), "{text}");
        assert!(
            text.contains("- A against C: median 8.5 against 4.5: keep the extra text"),
            "{text}"
        );
        assert!(text.contains("plan.toml changed"), "{text}");
    }

    #[test]
    fn a_board_comparison_talks_about_the_board_and_shows_the_tokens() {
        let line = |outcome| {
            let comparison = Comparison {
                bigger: Condition::A,
                smaller: Condition::D,
                bigger_median: Some(8.0),
                smaller_median: Some(5.0),
                bigger_tokens: Some(1200),
                smaller_tokens: Some(1000),
                outcome,
            };
            comparison_line(&comparison, 2.0)
        };

        assert_eq!(
            line(Outcome::Keep),
            "- A against D: median 8.0 against 5.0: keep the fact board: it earns its place. \
             Median tokens 1200 against 1000.\n"
        );
        assert!(line(Outcome::Remove).contains("leave the fact board off"));
    }
}
