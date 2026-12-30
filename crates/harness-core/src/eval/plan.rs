//! `plan.toml`: what an eval checks, written before the first run. Its hash
//! goes into `eval.json`, so the plan cannot change once runs have started.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::config::AgentKind;

/// The version of `plan.toml` this program writes and reads.
pub const PLAN_VERSION: u32 = 1;

/// The fewest and the most repeats per condition. One run says nothing about
/// noise; ten per condition is already a long, costly eval.
pub const REPLICATES: std::ops::RangeInclusive<u32> = 2..=10;

/// Points out of 10 the probe tests give by default; the judge gives the rest.
const DEFAULT_PROBE_WEIGHT: u32 = 6;

/// How much higher the bigger set's median must be by default to stay.
const DEFAULT_MIN_GAIN: f64 = 2.0;

/// Which text a run's prompt holds: A, B and C from the most to the least, D
/// for the fact board alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Condition {
    /// Everything as now: common rules, the role's skill, the agent note,
    /// the chosen optional skills.
    A,
    /// Only the role's own skill.
    B,
    /// No skills: only the harness's frame (task, rights, handoff format).
    C,
    /// Everything as in A, but without the fact board (see
    /// [`crate::task::board`]); A then has the board switched on.
    D,
}

impl Condition {
    /// The letter, as in `plan.toml`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Condition::A => "A",
            Condition::B => "B",
            Condition::C => "C",
            Condition::D => "D",
        }
    }
}

impl fmt::Display for Condition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Condition {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.trim() {
            "A" | "a" => Ok(Condition::A),
            "B" | "b" => Ok(Condition::B),
            "C" | "c" => Ok(Condition::C),
            "D" | "d" => Ok(Condition::D),
            other => Err(format!("{other:?} is not a condition (A, B, C or D)")),
        }
    }
}

/// The rule that decides, written down before the first run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    /// The bigger set of text stays only if its median is this much higher.
    pub min_gain: f64,
    /// Points out of 10 from the probe tests; the judge gives the rest.
    pub probe_weight: u32,
}

/// The whole `plan.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    /// The format's version, [`PLAN_VERSION`].
    pub schema_version: u32,
    /// The task the frozen step comes from.
    pub task: String,
    /// The step that is run again, for example `round-02/03-tester`.
    pub step: String,
    /// The agent that works as the role in every run.
    pub agent: AgentKind,
    /// The agent that scores the runs; another model than `agent`.
    pub judge: AgentKind,
    /// The conditions compared, from the most text to the least.
    pub conditions: Vec<Condition>,
    /// Runs per condition.
    pub replicates: u32,
    /// The hidden probe tests, a folder next to `plan.toml`.
    pub probes: String,
    /// How to run them on a run's result; empty until the user fills it in.
    pub probe_command: String,
    /// Probes whose failure keeps the bigger set whatever the scores say.
    pub hard_probes: Vec<String>,
    /// How the result is decided.
    pub rule: Rule,
}

impl Plan {
    /// A plan with the default rule, probes folder and no probe command yet.
    pub fn new(task: &str, step: &str, agent: AgentKind, judge: AgentKind) -> Self {
        Self {
            schema_version: PLAN_VERSION,
            task: task.to_string(),
            step: step.to_string(),
            agent,
            judge,
            conditions: vec![Condition::A, Condition::B, Condition::C],
            replicates: 3,
            probes: "probes/".to_string(),
            probe_command: String::new(),
            hard_probes: Vec::new(),
            rule: Rule {
                min_gain: DEFAULT_MIN_GAIN,
                probe_weight: DEFAULT_PROBE_WEIGHT,
            },
        }
    }

    /// Does this eval compare a step with and without the fact board?
    pub fn compares_board(&self) -> bool {
        self.conditions.contains(&Condition::D)
    }

    /// Reads and checks a `plan.toml` text.
    ///
    /// # Errors
    ///
    /// The text is not TOML of this shape, or a value is out of range.
    pub fn parse(text: &str) -> Result<Self, String> {
        let plan: Plan = toml::from_str(text).map_err(|e| e.to_string())?;
        plan.check()?;
        Ok(plan)
    }

    /// The `plan.toml` text, with a comment above each value so the user can
    /// edit it before the first run.
    ///
    /// # Errors
    ///
    /// Only when the plan cannot be written as TOML, which a checked plan can.
    pub fn render(&self) -> Result<String, String> {
        let body = toml::to_string(self).map_err(|e| e.to_string())?;
        Ok(format!("{HEADER}{body}"))
    }

    /// The values are in range and the judge is another agent than the role's.
    ///
    /// # Errors
    ///
    /// Says which value is wrong and what it may be.
    pub fn check(&self) -> Result<(), String> {
        if self.schema_version != PLAN_VERSION {
            return Err(format!(
                "schema_version {} is not {PLAN_VERSION}: this harness reads only that version",
                self.schema_version
            ));
        }
        if !REPLICATES.contains(&self.replicates) {
            return Err(format!(
                "replicates {} must be {} to {}",
                self.replicates,
                REPLICATES.start(),
                REPLICATES.end()
            ));
        }
        let mut sorted = self.conditions.clone();
        sorted.sort();
        sorted.dedup();
        if sorted.len() < 2 || sorted != self.conditions {
            return Err(
                "conditions: at least two of A, B, C (or A and D), in this order, each once".into(),
            );
        }
        if self.compares_board() && self.conditions != [Condition::A, Condition::D] {
            return Err(
                "conditions: D (no fact board) is compared only with A, as \"A\", \"D\": B and C \
                 also differ in the skills"
                    .into(),
            );
        }
        if self.judge == self.agent {
            return Err(format!(
                "the judge must be another agent than the role's ({}): a model is kind to its own work",
                self.agent.as_str()
            ));
        }
        let probes = std::path::Path::new(&self.probes);
        let inside = probes
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)));
        if self.probes.is_empty() || !inside {
            return Err(format!(
                "probes {:?} must be a folder next to plan.toml, like \"probes/\"",
                self.probes
            ));
        }
        if !(0.0..=10.0).contains(&self.rule.min_gain) || self.rule.probe_weight > 10 {
            return Err("rule: min_gain 0 to 10, probe_weight 0 to 10".into());
        }
        Ok(())
    }
}

/// What the top of `plan.toml` says, for the user who opens it.
const HEADER: &str = "\
# Eval plan, written before the first run (harness eval). Change it only
# before the first run: the harness keeps its hash and refuses a changed plan.
# conditions: A = all text as now, B = only the role's skill, C = no skills.
# A and D: D = as A but without the fact board, to check the board itself.
# probe_command runs the hidden tests in `probes` on each run's result.
# rule: the bigger set stays only if its median is min_gain points higher.

";

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> Plan {
        Plan::new(
            "task-012",
            "round-02/03-tester",
            AgentKind::Claude,
            AgentKind::Codex,
        )
    }

    #[test]
    fn a_rendered_plan_reads_back_the_same() {
        let text = plan().render().unwrap();

        assert!(text.starts_with("# Eval plan"), "{text}");
        assert!(text.contains("agent = \"claude\""), "{text}");
        assert_eq!(Plan::parse(&text).unwrap(), plan());
    }

    /// A change that makes a plan wrong.
    type Change = fn(&mut Plan);

    #[test]
    fn a_wrong_plan_is_refused_with_the_reason() {
        let cases: [(Change, &str); 6] = [
            (|p| p.judge = AgentKind::Claude, "another agent"),
            (|p| p.replicates = 1, "replicates 1"),
            (|p| p.conditions = vec![Condition::A], "at least two"),
            (
                |p| p.conditions = vec![Condition::C, Condition::A],
                "in this order",
            ),
            (
                |p| p.conditions = vec![Condition::A, Condition::C, Condition::D],
                "compared only with A",
            ),
            (|p| p.schema_version = 2, "schema_version 2"),
        ];
        for (change, expected) in cases {
            let mut wrong = plan();
            change(&mut wrong);

            let error = wrong.check().unwrap_err();

            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn a_plan_may_compare_the_fact_board() {
        let mut board = plan();
        board.conditions = vec![Condition::A, Condition::D];

        board.check().unwrap();

        assert!(board.compares_board());
        assert!(!plan().compares_board());
    }

    #[test]
    fn conditions_are_read_from_letters() {
        assert_eq!("b".parse::<Condition>(), Ok(Condition::B));
        assert_eq!("D".parse::<Condition>(), Ok(Condition::D));
        "E".parse::<Condition>().unwrap_err();
    }
}
