//! What goes into a role's temporary Muse config folder (`muse/settings.json`
//! with the role's MCP servers and nothing else), and git's refusal to push.

use std::process::Command;

use harness_core::mcp::McpServer;

/// Where a push may go: every remote address starts with one of these.
/// Fetching is not touched.
const PUSH_PREFIXES: [&str; 6] = ["https://", "http://", "ssh://", "git://", "git@", "file://"];

/// The made-up address scheme pushes are sent to; git has no helper for it,
/// so the push stops with "'remote-harness-refused-push' is not a git command".
const REFUSED_PUSH: &str = "url.harness-refused-push://.pushInsteadOf";

/// Muse has no deny list the harness can fill, and `git push` needs no
/// write to `.git`, so git itself is told (through `GIT_CONFIG_COUNT`, the
/// same as `git -c`) to send every push to an address that does not exist.
/// No role may push (`DENIED_FOR_ALL`); the harness pushes task branches
/// itself, outside the role. A determined agent could undo it with its own
/// `-c`, as it could get round any deny list; the prompt forbids looking for
/// such a way.
pub(super) fn refuse_push(command: &mut Command) {
    command.env("GIT_CONFIG_COUNT", PUSH_PREFIXES.len().to_string());
    for (index, prefix) in PUSH_PREFIXES.iter().enumerate() {
        command
            .env(format!("GIT_CONFIG_KEY_{index}"), REFUSED_PUSH)
            .env(format!("GIT_CONFIG_VALUE_{index}"), prefix);
    }
}

/// The settings format Muse Code reads; it refuses a file without it.
const SCHEMA_VERSION: u32 = 1;

/// `{"schema_version": 1, "mcp_servers": {"<name>": {"transport": "stdio",
/// "command", "args", "env"}}}`. It holds the servers' secrets, so it is
/// written only into the private temporary folder.
pub(super) fn settings_json(servers: &[McpServer]) -> String {
    let servers: serde_json::Map<String, serde_json::Value> = servers
        .iter()
        .map(|server| {
            let env: serde_json::Map<String, serde_json::Value> = server
                .env
                .iter()
                .map(|(name, value)| (name.clone(), value.expose().into()))
                .collect();
            let spec = serde_json::json!({
                "transport": "stdio",
                "command": server.command,
                "args": server.args,
                "env": env,
            });
            (server.name.clone(), spec)
        })
        .collect();
    let settings = serde_json::json!({
        "schema_version": SCHEMA_VERSION,
        "mcp_servers": servers,
    });
    serde_json::to_string_pretty(&settings).expect("the settings are plain JSON")
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_core::secret::Secret;

    #[test]
    fn git_sends_every_push_nowhere() {
        let mut command = Command::new("git");
        refuse_push(&mut command);
        let env: std::collections::BTreeMap<String, String> = command
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_str()?.into(), v?.to_str()?.into())))
            .collect();
        assert_eq!(env["GIT_CONFIG_COUNT"], "6");
        for index in 0..6 {
            assert_eq!(env[&format!("GIT_CONFIG_KEY_{index}")], REFUSED_PUSH);
        }
        assert_eq!(env["GIT_CONFIG_VALUE_0"], "https://");
        assert_eq!(env["GIT_CONFIG_VALUE_4"], "git@");
    }

    #[test]
    fn settings_without_servers_still_name_the_schema() {
        let settings: serde_json::Value = serde_json::from_str(&settings_json(&[])).unwrap();
        assert_eq!(settings["schema_version"], 1);
        assert_eq!(settings["mcp_servers"], serde_json::json!({}));
    }

    #[test]
    fn the_roles_servers_are_written_with_their_env() {
        let server = McpServer {
            name: "context7".into(),
            command: "npx".into(),
            args: vec!["-y".into(), "ctx".into()],
            env: [("KEY".to_string(), Secret::new("abc"))].into(),
        };
        let settings: serde_json::Value = serde_json::from_str(&settings_json(&[server])).unwrap();
        let context7 = &settings["mcp_servers"]["context7"];
        assert_eq!(context7["transport"], "stdio");
        assert_eq!(context7["command"], "npx");
        assert_eq!(context7["args"][1], "ctx");
        assert_eq!(context7["env"]["KEY"], "abc");
    }
}
