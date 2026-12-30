//! `scores.json` and the rule that decides: does the bigger set of text
//! earn its place over the smaller one?

use serde::{Deserialize, Serialize};

use super::plan::{Condition, Rule};
use super::state::RunRecord;

/// The version of `scores.json` this program writes and reads.
pub const SCORES_VERSION: u32 = 1;

/// One run's score, 0 to 10.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Score {
    /// The run's blind label, `R1` ...
    pub label: String,
    /// Points from the probe tests.
    pub probes: f64,
    /// Points from the judge's rubric.
    pub judge: f64,
    /// `probes + judge`.
    pub total: f64,
    /// The judge's reason in one sentence.
    pub judge_reason: String,
}

/// The whole `scores.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scores {
    /// The format's version, [`SCORES_VERSION`].
    pub schema_version: u32,
    /// One score per scored run.
    pub scores: Vec<Score>,
}

/// What the rule says about a bigger set of text against a smaller one.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// It earns its place: its median is at least `min_gain` higher, or the
    /// smaller set failed a hard probe.
    Keep,
    /// It does no better than the smaller set: remove the extra text.
    Remove,
    /// Better, but by less than `min_gain`: run more repeats (5) to tell.
    Unclear,
    /// Not every run of the two conditions is done, valid and scored yet.
    NotEnoughRuns,
}

/// One comparison: the bigger condition, the smaller, their medians, the outcome.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    /// The condition with more text.
    pub bigger: Condition,
    /// The condition with less text.
    pub smaller: Condition,
    /// The median total of the bigger one's valid runs.
    pub bigger_median: Option<f64>,
    /// The median total of the smaller one's valid runs.
    pub smaller_median: Option<f64>,
    /// The median tokens of the bigger one's valid runs. Only shown: the rule
    /// decides by the scores.
    pub bigger_tokens: Option<u64>,
    /// The median tokens of the smaller one's valid runs.
    pub smaller_tokens: Option<u64>,
    /// What the rule says.
    pub outcome: Outcome,
}

/// Compares each condition with the next smaller one (A with B, B with C),
/// or A with D.
pub fn compare(
    conditions: &[Condition],
    replicates: u32,
    runs: &[RunRecord],
    scores: &[Score],
    rule: &Rule,
) -> Vec<Comparison> {
    conditions
        .windows(2)
        .map(|pair| {
            let bigger = totals(pair[0], runs, scores);
            let smaller = totals(pair[1], runs, scores);
            let hard_failed = runs
                .iter()
                .any(|run| run.condition == pair[1] && run.valid && run.hard_failed);
            let enough = |totals: &[f64]| totals.len() >= replicates as usize;
            let outcome = if hard_failed {
                Outcome::Keep
            } else if !enough(&bigger) || !enough(&smaller) {
                Outcome::NotEnoughRuns
            } else {
                decide(median(&bigger), median(&smaller), rule.min_gain)
            };
            Comparison {
                bigger: pair[0],
                smaller: pair[1],
                bigger_median: median(&bigger),
                smaller_median: median(&smaller),
                bigger_tokens: median_tokens(pair[0], runs),
                smaller_tokens: median_tokens(pair[1], runs),
                outcome,
            }
        })
        .collect()
}

/// The rule for two medians.
fn decide(bigger: Option<f64>, smaller: Option<f64>, min_gain: f64) -> Outcome {
    let (Some(bigger), Some(smaller)) = (bigger, smaller) else {
        return Outcome::NotEnoughRuns;
    };
    let gain = bigger - smaller;
    if gain >= min_gain {
        Outcome::Keep
    } else if gain <= 0.0 {
        Outcome::Remove
    } else {
        Outcome::Unclear
    }
}

/// The totals of the valid, scored runs of `condition`.
fn totals(condition: Condition, runs: &[RunRecord], scores: &[Score]) -> Vec<f64> {
    runs.iter()
        .filter(|run| run.condition == condition && run.valid)
        .filter_map(|run| scores.iter().find(|score| score.label == run.label))
        .map(|score| score.total)
        .collect()
}

/// The median tokens of the valid runs of `condition`; `None` unless every
/// one of them says how many it used, so both sides count the same way.
fn median_tokens(condition: Condition, runs: &[RunRecord]) -> Option<u64> {
    let mut tokens = runs
        .iter()
        .filter(|run| run.condition == condition && run.valid)
        .map(|run| run.tokens)
        .collect::<Option<Vec<u64>>>()?;
    tokens.sort_unstable();
    let middle = tokens.len() / 2;
    // The same as `median` below, for whole numbers.
    if tokens.len() % 2 == 1 {
        Some(tokens[middle])
    } else {
        Some(u64::midpoint(
            *tokens.get(middle.checked_sub(1)?)?,
            tokens[middle],
        ))
    }
}

/// The middle value (the mean of the two middle ones for an even count).
fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        Some(sorted[middle])
    } else {
        Some(f64::midpoint(sorted[middle - 1], sorted[middle]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULE: Rule = Rule {
        min_gain: 2.0,
        probe_weight: 6,
    };

    fn run(label: &str, condition: Condition) -> RunRecord {
        RunRecord {
            label: label.to_string(),
            condition,
            status: "done".to_string(),
            valid: true,
            why: None,
            hard_failed: false,
            tokens: None,
        }
    }

    fn score(label: &str, total: f64) -> Score {
        Score {
            label: label.to_string(),
            probes: 0.0,
            judge: 0.0,
            total,
            judge_reason: String::new(),
        }
    }

    /// Runs R1-R3 under A and R4-R6 under B with these totals.
    fn outcome(a: [f64; 3], b: [f64; 3]) -> Outcome {
        let runs: Vec<RunRecord> = (1..=6)
            .map(|n| {
                run(
                    &format!("R{n}"),
                    if n <= 3 { Condition::A } else { Condition::B },
                )
            })
            .collect();
        let scores: Vec<Score> = a
            .iter()
            .chain(b.iter())
            .enumerate()
            .map(|(i, total)| score(&format!("R{}", i + 1), *total))
            .collect();
        let found = compare(&[Condition::A, Condition::B], 3, &runs, &scores, &RULE);
        found[0].outcome.clone()
    }

    #[test]
    fn the_rule_keeps_removes_or_asks_for_more_runs() {
        assert_eq!(outcome([8.0, 9.0, 7.0], [5.0, 6.0, 9.0]), Outcome::Keep);
        assert_eq!(outcome([6.0, 6.0, 6.0], [6.0, 7.0, 5.0]), Outcome::Remove);
        assert_eq!(outcome([7.0, 7.0, 7.0], [6.0, 6.0, 6.0]), Outcome::Unclear);
    }

    #[test]
    fn missing_scores_are_not_enough_runs() {
        let runs = [run("R1", Condition::A), run("R2", Condition::B)];

        let found = compare(&[Condition::A, Condition::B], 1, &runs, &[], &RULE);

        assert_eq!(found[0].outcome, Outcome::NotEnoughRuns);
        assert_eq!(found[0].bigger_median, None);
    }

    #[test]
    fn a_hard_probe_failed_by_the_smaller_set_keeps_the_bigger_one() {
        let mut small = run("R2", Condition::B);
        small.hard_failed = true;
        let runs = [run("R1", Condition::A), small];
        let scores = [score("R1", 1.0), score("R2", 9.0)];

        let found = compare(&[Condition::A, Condition::B], 1, &runs, &scores, &RULE);

        assert_eq!(found[0].outcome, Outcome::Keep);
    }

    #[test]
    fn the_median_of_an_even_count_is_the_mean_of_the_middle_two() {
        assert_eq!(median(&[1.0, 9.0, 3.0, 5.0]), Some(4.0));
        assert_eq!(median(&[]), None);
    }

    #[test]
    fn tokens_are_compared_only_when_every_valid_run_says_them() {
        let with = |label: &str, condition, tokens| RunRecord {
            tokens,
            ..run(label, condition)
        };
        let mut runs = vec![
            with("R1", Condition::A, Some(100)),
            with("R2", Condition::A, Some(300)),
            with("R3", Condition::D, Some(90)),
            with("R4", Condition::D, None),
        ];

        assert_eq!(median_tokens(Condition::A, &runs), Some(200));
        assert_eq!(median_tokens(Condition::D, &runs), None);
        assert_eq!(median_tokens(Condition::B, &runs), None);
        // A run that does not count is not asked.
        runs[3].valid = false;
        assert_eq!(median_tokens(Condition::D, &runs), Some(90));
    }
}
