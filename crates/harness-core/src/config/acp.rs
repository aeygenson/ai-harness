//! `[acp]`: how to start the agent that roles with `agent = "acp"` run, and
//! `[acp.roles.<role>]`: a role's own command or environment for it.
//!
//! ```toml
//! [acp]
//! command = "opencode"
//! args = ["acp"]
//!
//! [acp.roles.architect]
//! env = { OPENCODE_CONFIG = "/home/me/.config/opencode/read-only.json" }
//! ```
//!
//! A profile only adds variables (never one the harness sets, nor a key) or
//! changes the program. The harness still answers every permission request
//! the agent sends by the role's rights, but an agent asks only when its own
//! settings say so: a settings file that allows everything means no questions,
//! and then only the git check after the role and the tripwire remain.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::mcp::{self, SECRET_PREFIX};
use crate::task::handoff::Role;

/// `[acp]`: how to start an agent that speaks the Agent Client Protocol,
/// for example `command = "opencode"` with `args = ["acp"]`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcpConfig {
    /// The program, by name (looked up in `PATH`) or as a full path.
    pub command: String,
    /// Its arguments that start it in ACP mode.
    #[serde(default)]
    pub args: Vec<String>,
    /// A role's own command or environment; roles not named use the above.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub roles: BTreeMap<Role, AcpRoleConfig>,
}

/// `[acp.roles.<role>]`: what one role changes in how the agent starts.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcpRoleConfig {
    /// The role's own program; `None` keeps the one in `[acp]`.
    #[serde(default)]
    pub command: Option<String>,
    /// The arguments of the role's own program (only with `command`).
    #[serde(default)]
    pub args: Vec<String>,
    /// Environment variables for the agent, such as the path of a settings
    /// file. Plain values only: `harness.toml` is committed to git.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// How one role starts the ACP agent: `[acp]` with the role's changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpCommand {
    /// The program.
    pub command: String,
    /// Its arguments.
    pub args: Vec<String>,
    /// Variables added to the agent's environment.
    pub env: BTreeMap<String, String>,
}

impl AcpConfig {
    /// How `role` starts the agent: its own command, if it has one, and its
    /// own environment variables.
    pub fn for_role(&self, role: Role) -> AcpCommand {
        let profile = self.roles.get(&role);
        let own = profile.and_then(|profile| profile.command.as_ref());
        let (command, args) = match (own, profile) {
            (Some(command), Some(profile)) => (command.clone(), profile.args.clone()),
            _ => (self.command.clone(), self.args.clone()),
        };
        let env = profile.map_or_default(|profile| profile.env.clone());
        AcpCommand { command, args, env }
    }

    /// Why the role profiles cannot be used; `roles` are the scenario's roles.
    pub(super) fn check(&self, roles: &[Role]) -> Result<(), String> {
        for (role, profile) in &self.roles {
            if !roles.contains(role) {
                let names: Vec<&str> = roles.iter().map(|r| r.as_str()).collect();
                return Err(format!(
                    "[acp.roles.{role}] is not a role of this scenario; its roles are {}",
                    names.join(", ")
                ));
            }
            profile.check(*role)?;
        }
        Ok(())
    }
}

impl AcpRoleConfig {
    /// Why this profile of `role` cannot be used: arguments without a
    /// program, a bad variable name or a secret in a value.
    pub fn check(&self, role: Role) -> Result<(), String> {
        if self
            .command
            .as_deref()
            .is_some_and(|command| command.trim().is_empty())
        {
            return Err(format!("[acp.roles.{role}] has an empty command"));
        }
        if self.command.is_none() && !self.args.is_empty() {
            return Err(format!(
                "[acp.roles.{role}] has args but no command; add the command they belong to"
            ));
        }
        for (name, value) in &self.env {
            check_variable(role, name, value)?;
        }
        Ok(())
    }
}

/// Variables that make a program load other code or change what git does
/// (`GIT_CONFIG_*` could turn an alias into `git commit` past the command
/// check), so a profile may not set them.
const CODE_PREFIXES: &[&str] = &["GIT_", "LD_", "DYLD_"];
/// See [`CODE_PREFIXES`].
const CODE_NAMES: &[&str] = &[
    "NODE_OPTIONS",
    "NODE_PATH",
    "BASH_ENV",
    "ENV",
    "PYTHONPATH",
    "PYTHONSTARTUP",
    "PERL5OPT",
    "RUBYOPT",
];
/// Parts of a name that usually hold a key: such a value would sit in git
/// and in the agent's environment.
const KEY_WORDS: &[&str] = &["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL"];

/// A variable name that adds to the agent's environment without replacing
/// what the harness sets, and a value that is not a secret.
fn check_variable(role: Role, name: &str, value: &str) -> Result<(), String> {
    if !mcp::is_variable_name(name) {
        return Err(format!(
            "[acp.roles.{role}] env: `{name}` is not a variable name; use capitals, digits and _"
        ));
    }
    let code = CODE_NAMES.contains(&name) || CODE_PREFIXES.iter().any(|p| name.starts_with(p));
    if mcp::is_reserved_variable(name) || code {
        return Err(format!(
            "[acp.roles.{role}] env: `{name}` is set by the harness or changes how programs \
             run; a profile may only add variables such as OPENCODE_CONFIG"
        ));
    }
    // An agent can read its own environment, and harness.toml goes into git,
    // so a key never belongs here (AGENTS.md, Security).
    if value.starts_with(SECRET_PREFIX) || KEY_WORDS.iter().any(|word| name.contains(word)) {
        return Err(format!(
            "[acp.roles.{role}] env {name}: keys and secrets cannot be passed to an agent's \
             environment; keep the key in the agent's own settings file instead"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    const BASE: &str = "[acp]\ncommand = \"opencode\"\nargs = [\"acp\"]\n";

    #[test]
    fn a_role_without_a_profile_uses_the_common_command() {
        let config = Config::parse(BASE).unwrap().acp.unwrap();

        let command = config.for_role(Role::Developer);

        assert_eq!(command.command, "opencode");
        assert_eq!(command.args, ["acp"]);
        assert!(command.env.is_empty());
    }

    #[test]
    fn a_profile_adds_variables_or_its_own_command() {
        let text = format!(
            "{BASE}[acp.roles.architect]\nenv = {{ OPENCODE_CONFIG = \"/c/read.json\" }}\n\
             [acp.roles.developer]\ncommand = \"/bin/dev-agent\"\n"
        );
        let config = Config::parse(&text).unwrap().acp.unwrap();

        let architect = config.for_role(Role::Architect);
        let developer = config.for_role(Role::Developer);

        assert_eq!(architect.command, "opencode");
        assert_eq!(architect.args, ["acp"]);
        assert_eq!(architect.env["OPENCODE_CONFIG"], "/c/read.json");
        // A role's own program does not take the common arguments.
        assert_eq!(developer.command, "/bin/dev-agent");
        assert_eq!(developer.args, Vec::<String>::new());
    }

    #[test]
    fn bad_profiles_are_refused() {
        for (profile, expected) in [
            (
                "[acp.roles.architect]\nenv = { X = \"secret:x\" }\n",
                "secrets",
            ),
            (
                "[acp.roles.architect]\nenv = { MY_API_KEY = \"sk\" }\n",
                "secrets",
            ),
            (
                "[acp.roles.architect]\nenv = { OPENAI_BASE = \"u\" }\n",
                "set by the harness",
            ),
            (
                "[acp.roles.architect]\nenv = { PATH = \"/x\" }\n",
                "set by the harness",
            ),
            (
                "[acp.roles.architect]\nenv = { GIT_CONFIG_COUNT = \"1\" }\n",
                "changes how",
            ),
            (
                "[acp.roles.architect]\nenv = { LD_PRELOAD = \"/x.so\" }\n",
                "changes how",
            ),
            (
                "[acp.roles.architect]\nenv = { Path = \"/x\" }\n",
                "not a variable name",
            ),
            ("[acp.roles.architect]\ncommand = \" \"\n", "empty command"),
            (
                "[acp.roles.architect]\nenv = { \"A B\" = \"1\" }\n",
                "not a variable name",
            ),
            (
                "[acp.roles.architect]\nenv = { 1A = \"1\" }\n",
                "not a variable name",
            ),
            ("[acp.roles.architect]\nargs = [\"acp\"]\n", "no command"),
            (
                "[acp.roles.human]\ncommand = \"x\"\n",
                "not a role of this scenario",
            ),
        ] {
            let error = Config::parse(&format!("{BASE}{profile}")).unwrap_err();

            assert!(error.to_string().contains(expected), "{profile}: {error}");
        }
    }
}
