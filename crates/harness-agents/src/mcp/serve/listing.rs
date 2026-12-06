//! One entry of the `tools/list` answer: a tool's name, description,
//! arguments and whether it only reads.

use serde_json::{json, Value};

/// One entry of the tool list, for a tool that only reads.
pub(super) fn tool(name: &str, description: &str, properties: &Value, required: &[&str]) -> Value {
    entry(name, description, properties, required, true)
}

/// One entry of the tool list, for a tool that changes something.
pub(super) fn action(
    name: &str,
    description: &str,
    properties: &Value,
    required: &[&str],
) -> Value {
    entry(name, description, properties, required, false)
}

/// One entry of the tool list; `read_only` becomes `readOnlyHint`.
fn entry(
    name: &str,
    description: &str,
    properties: &Value,
    required: &[&str],
    read_only: bool,
) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": { "type": "object", "properties": properties, "required": required },
        "annotations": { "readOnlyHint": read_only },
    })
}
