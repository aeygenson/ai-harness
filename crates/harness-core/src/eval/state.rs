//! `eval.json`: what the harness keeps about an eval. The user does not edit
//! it: it holds the plan's hash, the shuffled order of the runs and how
//! each run went.

use serde::{Deserialize, Serialize};

use super::plan::{Condition, Plan};

/// The version of `eval.json` this program writes and reads.
pub const STATE_VERSION: u32 = 1;

/// Where an eval is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Planned; no run yet, so the plan may still change.
    Planned,
    /// Runs have started; the plan is fixed.
    Running,
    /// Every run is done and scored.
    Done,
}

impl Stage {
    /// The word for the stage, as in `eval.json`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Stage::Planned => "planned",
            Stage::Running => "running",
            Stage::Done => "done",
        }
    }
}

/// How one run went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecord {
    /// The run's blind label, `R1`, `R2` ...
    pub label: String,
    /// The condition it ran under; never shown to the judge.
    pub condition: Condition,
    /// `done` or `failed`.
    pub status: String,
    /// False when the run is not counted, for example because the agent read
    /// skill files it should not have had.
    pub valid: bool,
    /// Why the run is not counted, or why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// A hard probe failed in this run.
    #[serde(default)]
    pub hard_failed: bool,
    /// Tokens the role's agent read and wrote in the step and in refused
    /// attempts before it, cached ones included; `None` when a log does not say (see [`crate::retro::usage`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
}

/// The whole `eval.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalState {
    /// The format's version, [`STATE_VERSION`].
    pub schema_version: u32,
    /// The hash of `plan.toml` (see [`crate::skills::fingerprint`]).
    pub plan_hash: String,
    /// Where the eval is.
    pub state: Stage,
    /// The conditions in the order they run; the n-th is run `R<n>`.
    pub order: Vec<Condition>,
    /// The runs so far.
    pub runs: Vec<RunRecord>,
}

impl EvalState {
    /// A planned eval for `plan`, whose text is `plan_text`. `seed` (the
    /// eval's id) decides the order, so it is the same every time.
    pub fn new(plan: &Plan, plan_text: &str, seed: &str) -> Self {
        Self {
            schema_version: STATE_VERSION,
            plan_hash: crate::skills::fingerprint(plan_text),
            state: Stage::Planned,
            order: shuffled(&plan.conditions, plan.replicates, seed),
            runs: Vec::new(),
        }
    }

    /// Is `plan_text` still the plan this eval was made with?
    pub fn plan_unchanged(&self, plan_text: &str) -> bool {
        self.plan_hash == crate::skills::fingerprint(plan_text)
    }
}

/// Every condition `replicates` times, mixed: runs of one condition must not
/// come one after another, or the time of day and the agent's limits would
/// differ by condition. A small hash of `seed` and the position mixes them
/// the same way each time (no random number crate needed).
pub fn shuffled(conditions: &[Condition], replicates: u32, seed: &str) -> Vec<Condition> {
    let mut order: Vec<(String, Condition)> = (0..replicates)
        .flat_map(|round| conditions.iter().map(move |c| (round, *c)))
        .map(|(round, condition)| {
            let key = crate::skills::fingerprint(&format!("{seed}/{round}/{condition}"));
            (key, condition)
        })
        .collect();
    order.sort();
    order.into_iter().map(|(_, condition)| condition).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AgentKind;

    #[test]
    fn the_order_holds_each_condition_as_often_and_is_mixed() {
        let conditions = [Condition::A, Condition::B, Condition::C];

        let order = shuffled(&conditions, 3, "eval-001");

        assert_eq!(order.len(), 9);
        for condition in conditions {
            assert_eq!(order.iter().filter(|c| **c == condition).count(), 3);
        }
        let plain: Vec<Condition> = (0..3).flat_map(|_| conditions).collect();
        assert_ne!(order, plain, "mixed, not A, B, C, A, B, C ...");
        assert_eq!(
            order,
            shuffled(&conditions, 3, "eval-001"),
            "same every time"
        );
    }

    #[test]
    fn a_changed_plan_is_noticed() {
        let plan = Plan::new(
            "task-001",
            "round-01/02-tester",
            AgentKind::Claude,
            AgentKind::Codex,
        );
        let state = EvalState::new(&plan, "replicates = 3", "eval-001");

        assert!(state.plan_unchanged("replicates = 3"));
        assert!(!state.plan_unchanged("replicates = 5"));
        assert_eq!(state.state, Stage::Planned);
    }
}
