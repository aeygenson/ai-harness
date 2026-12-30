//! The JSON examples in `docs/handoff-format.md` must be what the harness
//! really reads, so the document cannot drift away from the code in
//! `task/handoff.rs` without a failing test.

#![cfg(test)]

use std::fs;
use std::path::Path;

use harness_core::task::board::BoardChange;
use harness_core::task::handoff::{AnswerTo, FileChange, Handoff, Issue};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

/// The text of every `json` code block in the document, in order.
fn json_blocks(markdown: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut current: Option<String> = None;
    for line in markdown.lines() {
        match current.as_mut() {
            None if line.trim() == "```json" => current = Some(String::new()),
            Some(block) if line.trim() == "```" => {
                blocks.push(std::mem::take(block));
                current = None;
            }
            Some(block) => {
                block.push_str(line);
                block.push('\n');
            }
            None => {}
        }
    }
    blocks
}

/// Reads `example` as a `T` and checks that every field the example names
/// comes back when the harness writes it again: a misspelt field that
/// serde quietly skips fails here.
fn read_as<T: DeserializeOwned + Serialize>(example: &Value) -> Result<(), String> {
    let parsed: T = serde_json::from_value(example.clone()).map_err(|e| e.to_string())?;
    let written = serde_json::to_value(&parsed).map_err(|e| e.to_string())?;
    let (Value::Object(example), Value::Object(written)) = (example, written) else {
        return Err("not a JSON object".to_string());
    };
    for (key, value) in example {
        if written.get(key) != Some(value) {
            return Err(format!("field `{key}` is not read as written"));
        }
    }
    Ok(())
}

/// Checks one example: a whole handoff when it has `schema_version`,
/// otherwise one of the parts the document describes on its own.
fn check(example: &Value) -> Result<(), String> {
    if example.get("schema_version").is_some() {
        let text = serde_json::to_string(example).map_err(|e| e.to_string())?;
        Handoff::from_json(&text).map_err(|e| e.to_string())?;
        return read_as::<Handoff>(example);
    }
    let attempts = [
        read_as::<FileChange>(example),
        read_as::<Issue>(example),
        read_as::<AnswerTo>(example),
        read_as::<BoardChange>(example),
    ];
    if attempts.iter().any(Result::is_ok) {
        return Ok(());
    }
    let reasons: Vec<String> = attempts.into_iter().filter_map(Result::err).collect();
    Err(reasons.join("; "))
}

#[test]
fn every_example_in_the_document_is_a_valid_handoff_or_part_of_one() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/handoff-format.md");
    let markdown = fs::read_to_string(path).unwrap();
    let blocks = json_blocks(&markdown);
    assert!(blocks.len() >= 5, "found only {} json blocks", blocks.len());
    let mut problems = Vec::new();
    for (number, block) in blocks.iter().enumerate() {
        let result = serde_json::from_str::<Value>(block)
            .map_err(|e| e.to_string())
            .and_then(|example| check(&example));
        if let Err(reason) = result {
            problems.push(format!("json block {}: {reason}\n{block}", number + 1));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn a_misspelt_field_is_caught() {
    let example = serde_json::json!({ "path": "a.rs", "acton": "read" });
    assert!(check(&example).is_err());
    let example = serde_json::json!({ "path": "a.rs", "action": "read" });
    check(&example).unwrap();
}
