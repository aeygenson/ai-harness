//! One change to the fact board, as a role writes it in `handoff.json`.

use serde::{Deserialize, Serialize};

use crate::text;

/// The longest text of one board change, in characters: a sentence or two.
pub const MAX_FACT_CHARS: usize = 300;

/// One change to the board, as a role writes it in `handoff.json`.
///
/// In JSON the field `op` says which one it is, for example
/// `{"op": "withdraw", "id": 2, "reason": "..."}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum BoardChange {
    /// Puts a new fact on the board; the harness gives it a number.
    Add {
        /// The fact, in a sentence or two.
        text: String,
        /// What shows it: a file, a section of the design or a command.
        source: String,
    },
    /// Replaces the text and the source of a fact.
    Update {
        /// The number of the fact.
        id: u32,
        /// The fact as it is now.
        text: String,
        /// What shows it.
        source: String,
    },
    /// Takes a fact off the board.
    Withdraw {
        /// The number of the fact.
        id: u32,
        /// Why it no longer holds.
        reason: String,
    },
}

impl BoardChange {
    /// Removes terminal control characters from the texts the agent wrote.
    pub fn make_text_safe(&mut self) {
        match self {
            Self::Add { text, source } | Self::Update { text, source, .. } => {
                *text = text::safe(text);
                *source = text::safe(source);
            }
            Self::Withdraw { reason, .. } => *reason = text::safe(reason),
        }
    }

    /// The name of the first text over [`MAX_FACT_CHARS`]; `None` if all fit.
    pub fn too_long_field(&self) -> Option<&'static str> {
        let too_long = |text: &str| text.chars().count() > MAX_FACT_CHARS;
        match self {
            Self::Add { text, .. } | Self::Update { text, .. } if too_long(text) => {
                Some("board.text")
            }
            Self::Add { source, .. } | Self::Update { source, .. } if too_long(source) => {
                Some("board.source")
            }
            Self::Withdraw { reason, .. } if too_long(reason) => Some("board.reason"),
            Self::Add { .. } | Self::Update { .. } | Self::Withdraw { .. } => None,
        }
    }

    /// True when a text the change needs is missing.
    pub(super) fn has_empty_text(&self) -> bool {
        match self {
            Self::Add { text, source } | Self::Update { text, source, .. } => {
                text.trim().is_empty() || source.trim().is_empty()
            }
            Self::Withdraw { reason, .. } => reason.trim().is_empty(),
        }
    }

    /// The change in one line, to name one that was not applied.
    pub(super) fn shown(&self) -> String {
        let line = |text: &str| text::safe_line(text, MAX_FACT_CHARS);
        match self {
            Self::Add { text, .. } => format!("add \"{}\"", line(text)),
            Self::Update { id, text, .. } => format!("update #{id} \"{}\"", line(text)),
            Self::Withdraw { id, reason } => format!("withdraw #{id} \"{}\"", line(reason)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_with_an_unknown_field_or_op_is_refused() {
        let read = serde_json::from_str::<BoardChange>;

        read(r#"{"op":"add","text":"a","source":"b"}"#).unwrap();
        read(r#"{"op":"add","text":"a","source":"b","id":1}"#).unwrap_err();
        read(r#"{"op":"add","text":"a"}"#).unwrap_err();
        read(r#"{"op":"clear"}"#).unwrap_err();
    }
}
