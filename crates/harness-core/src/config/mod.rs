//! Project settings: `.harness/harness.toml`.
//!
//! ```toml
//! scenario = "software"  # optional: the kind of project, see `crate::task::scenario`
//! max_rounds = 5
//! agent_timeout_minutes = 30
//! fact_board = true      # optional: see `crate::task::board`
//!
//! [roles.architect]
//! agent = "claude"
//! model = "opus"        # optional: otherwise the agent's default model
//! effort = "high"       # optional: how hard the model thinks (see `crate::models`)
//! skills = ["write-docs"]  # optional: see `crate::skills`
//!
//! [roles.security]
//! agent = "claude"
//! extra_commands = ["trivy fs"]  # optional: more checks, see `crate::task::commands`
//!
//! [github]              # optional: the project is on GitHub, see `github`
//! repo = "owner/name"
//! ```
//!
//! The folder also holds `edit` (changing `harness.toml` without losing
//! comments), `save` (checking and committing a changed file) and `projects`
//! (the list of the user's projects).

mod acp;
mod agent_kind;
pub mod edit;
mod github;
pub mod independence;
pub mod projects;
pub mod save;
pub mod trifecta;

pub use acp::{AcpCommand, AcpConfig, AcpRoleConfig};
pub use agent_kind::{AgentKind, UnknownAgent};
pub use github::{is_repo, GitHubConfig};

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::task::commands;
use crate::task::handoff::Role;
use crate::task::permissions::Commands;
use crate::task::scenario::Scenario;
use crate::task::DEFAULT_MAX_ROUNDS;

/// The name of the settings file inside a project's `.harness` folder.
pub const CONFIG_FILE: &str = "harness.toml";

/// What `harness init` writes into a new project.
pub const DEFAULT_CONFIG: &str = r#"# Settings of the AI harness for this project.

# The kind of project: it decides which roles work. Only "software" for now
# (architect, developer, tester, security).
scenario = "software"

max_rounds = 5
agent_timeout_minutes = 30

# Experimental: roles keep a short list of decisions and constraints that every
# later role of the task sees. It makes prompts a little longer.
# fact_board = true

# Which agent works as each role: "claude" (Claude Code), "codex" (Codex CLI),
# "antigravity" (Antigravity CLI), "dsh" (DeepSeek Harness, DeepSeek's own
# agent; the Agents tab («Sign in») saves the API key) or "dsh+nvidia" (the
# same agent with NVIDIA's free models from build.nvidia.com, with an NVIDIA key)
# or "cursor" (Cursor CLI; sign in on the Agents tab) or "muse" (Meta's Muse
# Code; sign in on the Agents tab) or "acp" (any agent that
# speaks the Agent Client Protocol, such as OpenCode, signed in with its own
# command; it uses its own model; its command is set once, also on the Roles tab:
#   [acp]
#   command = "opencode"
#   args = ["acp"]
# and a role may have its own profile: its own command and args, or plain
# variables such as the path of its own settings file, never a key:
#   [acp.roles.architect]
#   env = { OPENCODE_CONFIG = "/home/me/.config/opencode/read-only.json" }
# ).
# Add `model = "..."` to pick a model, for example "opus" for claude,
# "deepseek-v4-pro" for dsh (default "deepseek-flash") or "z-ai/glm-5.3" for
# dsh+nvidia (default "moonshotai/kimi-k2.6"), and (except with dsh+nvidia)
# `effort = "..."` for how hard it thinks, for example "high". `harness models`
# lists what each agent offers.
#
# MCP servers: describe each once, then list it in the roles that need it.
#   [mcp.context7]
#   command = "npx"
#   args = ["-y", "@upstash/context7-mcp"]
#   env = { CONTEXT7_API_KEY = "secret:context7" }  # `harness secret set context7`
#   [roles.developer]
#   mcp = ["context7"]
#
# Plugins (Claude Code and Codex): a plugin folder is kept in the project,
# by default in .harness/plugins/<name>/, and listed in the roles that need it.
# `agent` says whose plugin it is: "claude" (.claude-plugin/plugin.json) or
# "codex" (.codex-plugin/plugin.json).
#   [plugins.rust-review]
#   agent = "claude"
#   [roles.security]
#   plugins = ["rust-review"]
# `harness plugin add <name>` copies one from a catalog (`harness marketplace
# add owner/repo`) and writes `source` and `commit` here for later updates.
# A plugin with hooks or its own MCP servers is refused unless its settings
# say `allow_hooks = true` or `allow_mcp = true`. Codex plugins with apps
# (ChatGPT connectors) are refused.
#
# Skills are files in .harness/skills/<name>.md that start with
#   ---
#   description: one line about the skill
#   ---
# Each role picks its own: `skills = ["rust-errors"]` are listed in the prompt and
# the agent reads them when needed; `always_skills = ["style"]` go into the prompt
# in full.
#
# `harness retro <task> --suggest` asks the [retro] agent to read the history
# and propose skill changes; nothing changes until `harness retro apply`.
#
# The security role runs only checks (git diff, cargo audit, npm audit, ...).
# `harness retro` lists the commands it was refused; to allow one more, write
#   [roles.security]
#   extra_commands = ["trivy fs"]
# or run `harness allow-command security trivy fs`. The role may then run every
# command that starts with these words. Shells, interpreters, package managers,
# build tools, git and commands that change files are refused, but that list
# cannot be complete: allow only scanners you know.
#
# A project on GitHub: every new task then works on its own branch,
# harness/<task>, made from the branch checked out when the task is created.
#   [github]
#   repo = "owner/name"
#   base = "main"   # the branch pull requests go into

[retro]
agent = "claude"

[roles.architect]
agent = "claude"

[roles.developer]
agent = "claude"

[roles.tester]
agent = "claude"

[roles.security]
agent = "claude"
"#;

/// All settings of one project, as read from `.harness/harness.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// `scenario`: the kind of project; `software` when the line is missing.
    #[serde(default)]
    pub scenario: Scenario,
    /// `max_rounds`: how many rounds of sent-back work AI roles may do before the user decides.
    #[serde(default = "default_max_rounds")]
    pub max_rounds: u32,
    /// `agent_timeout_minutes`: how long one agent run may take, in minutes, before it is stopped.
    /// Time the computer slept counts too.
    #[serde(default = "default_timeout")]
    pub agent_timeout_minutes: u64,
    /// `fact_board`: roles keep a short list of facts for each other (see
    /// [`crate::task::board`]); off when the line is missing.
    #[serde(default)]
    pub fact_board: bool,
    /// `BTreeMap` keeps the roles sorted, so saved files are stable.
    #[serde(default)]
    pub roles: BTreeMap<Role, RoleConfig>,
    /// MCP servers the roles may use, by name; see `crate::mcp`.
    #[serde(default)]
    pub mcp: BTreeMap<String, McpConfig>,
    /// Agent plugins kept in the project, by name; see `crate::plugins`.
    #[serde(default)]
    pub plugins: BTreeMap<String, PluginConfig>,
    /// The agent that writes `harness retro --suggest`.
    #[serde(default)]
    pub retro: Option<RetroConfig>,
    /// The project's repository on GitHub; `None` keeps every task on the
    /// branch the user has checked out.
    #[serde(default)]
    pub github: Option<GitHubConfig>,
    /// The command of the agent that roles with `agent = "acp"` run.
    #[serde(default)]
    pub acp: Option<AcpConfig>,
}

/// `[retro]`: which agent reads the history and proposes skill changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetroConfig {
    /// The agent that does the retro.
    pub agent: AgentKind,
    /// The model to use; `None` means the agent's default model.
    #[serde(default)]
    pub model: Option<String>,
    /// The reasoning effort, such as "high"; the agent's default if not set.
    #[serde(default, deserialize_with = "effort")]
    pub effort: Option<String>,
}

/// `[roles.<role>]`: which agent works as one role, and what it gets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleConfig {
    /// The agent that works as this role.
    pub agent: AgentKind,
    /// The model to use; `None` means the agent's default model.
    #[serde(default)]
    pub model: Option<String>,
    /// The reasoning effort, such as "high"; the agent's default if not set.
    #[serde(default, deserialize_with = "effort")]
    pub effort: Option<String>,
    /// Skills from `.harness/skills/` the agent reads when it needs them.
    #[serde(default)]
    pub skills: Vec<String>,
    /// Skills put into the prompt in full every time.
    #[serde(default)]
    pub always_skills: Vec<String>,
    /// Names of the `[mcp.<name>]` servers this role gets.
    #[serde(default)]
    pub mcp: Vec<String>,
    /// Names of the `[plugins.<name>]` this role gets.
    #[serde(default)]
    pub plugins: Vec<String>,
    /// More commands a checking role (Security) may run, such as "trivy fs",
    /// on top of the built-in checks. Only Claude Code allows commands one by
    /// one, so only its rules change; other agents refuse just the denied ones.
    #[serde(default, deserialize_with = "extra_commands")]
    pub extra_commands: Vec<String>,
}

/// One plugin: a folder inside the project, for one kind of agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginConfig {
    /// Which agent can load it: Claude Code or Codex.
    pub agent: AgentKind,
    /// The folder, relative to the project; `.harness/plugins/<name>` if not set.
    #[serde(default)]
    pub path: Option<String>,
    /// A plugin's hooks run commands on their own; refused unless allowed here.
    #[serde(default)]
    pub allow_hooks: bool,
    /// A plugin's own MCP or LSP servers; refused unless allowed here.
    #[serde(default)]
    pub allow_mcp: bool,
    /// Where `harness plugin add` took it from: `<catalog>/<plugin>`.
    #[serde(default)]
    pub source: Option<String>,
    /// The git commit it was copied at, so updates can show what changed.
    #[serde(default)]
    pub commit: Option<String>,
}

/// One MCP server: a program the agent starts (`command`, `stdio`), or a
/// server on the web (`url`) the agent reaches through `harness mcp-remote`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpConfig {
    /// The program that is the server; `None` for a server on the web.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Command-line arguments for `command`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Variables for the server. A value `"secret:<name>"` is read from the
    /// secret `harness secret set <name>` saved; the file keeps only the name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// The address of a server on the web (streamable HTTP).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// HTTP headers for a web server, such as
    /// `Authorization = "Bearer secret:<name>"`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// How the user signs in to a web server; `None`: it needs no sign-in, or
    /// its headers carry the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<McpAuth>,
}

/// How the user signs in to an MCP server on the web.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum McpAuth {
    /// `auth = "oauth"`: a sign-in in the browser, once
    /// (`harness mcp login <name>`); the harness keeps the tokens.
    #[serde(rename = "oauth")]
    OAuth,
}

impl McpAuth {
    /// The name as written in `harness.toml`.
    pub fn as_str(self) -> &'static str {
        match self {
            McpAuth::OAuth => "oauth",
        }
    }
}

/// Why `harness.toml` could not be loaded.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The file could not be read, for example because it is missing.
    #[error("cannot read {path}: {source}")]
    Io {
        /// The file that could not be read, ready to show.
        path: String,
        /// The error from the operating system.
        #[source]
        source: std::io::Error,
    },
    /// The file was read but its contents are not valid settings.
    #[error("{path} is not valid: {source}")]
    Toml {
        /// The file that is not valid, ready to show.
        path: String,
        /// What is wrong, with the line, from the TOML reader.
        #[source]
        source: toml::de::Error,
    },
    /// The file has no `[roles.<role>]` for an AI role that needs one.
    #[error("no agent is set for the {0} role in harness.toml")]
    MissingRole(Role),
}

/// An effort level is a plain word: it goes into an agent's command line.
fn effort<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let value = Option::<String>::deserialize(d)?;
    match &value {
        Some(v) if v.is_empty() || !v.chars().all(|c| c.is_ascii_lowercase()) => {
            Err(serde::de::Error::custom(format!(
                "effort {v:?} is not allowed; use a word such as \"high\""
            )))
        }
        _ => Ok(value),
    }
}

/// Reads `extra_commands`, refusing a command that would allow too much
/// (see [`commands::check_extra_command`]).
fn extra_commands<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let list = Vec::<String>::deserialize(d)?;
    for command in &list {
        commands::check_extra_command(command).map_err(serde::de::Error::custom)?;
    }
    Ok(list)
}

fn default_max_rounds() -> u32 {
    DEFAULT_MAX_ROUNDS
}

fn default_timeout() -> u64 {
    30
}

impl Config {
    /// Reads settings from the text of a `harness.toml` file.
    ///
    /// A `[roles.<role>]` for a role that is not part of the scenario is an
    /// error, the same as a typo in a role name.
    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        let config: Self = toml::from_str(text)?;
        let roles = config.scenario.roles();
        if let Some(role) = config.roles.keys().find(|role| !roles.contains(role)) {
            let names: Vec<&str> = roles.iter().map(|r| r.as_str()).collect();
            // `custom` is how serde lets us make a reader error of our own text.
            return Err(serde::de::Error::custom(format!(
                "[roles.{role}] is not a role of the {} scenario; its roles are {}",
                config.scenario,
                names.join(", ")
            )));
        }
        // Extra commands only make sense for a role limited to checks: a role
        // without commands must stay without them, and one with any command
        // needs none.
        if let Some((role, _)) = config.roles.iter().find(|(role, settings)| {
            !settings.extra_commands.is_empty() && role.spec().commands != Commands::Checks
        }) {
            return Err(serde::de::Error::custom(format!(
                "[roles.{role}] cannot have extra_commands: only a role that runs checks \
                 (security) can"
            )));
        }
        if let Some(acp) = &config.acp {
            acp.check(roles).map_err(serde::de::Error::custom)?;
        }
        Ok(config)
    }

    /// Reads `<harness_dir>/harness.toml`.
    pub fn load(harness_dir: &Path) -> Result<Self, ConfigError> {
        let path = harness_dir.join(CONFIG_FILE);
        let shown = path.display().to_string();
        let text = fs::read_to_string(&path).map_err(|source| ConfigError::Io {
            path: shown.clone(),
            source,
        })?;
        Self::parse(&text).map_err(|source| ConfigError::Toml {
            path: shown,
            source,
        })
    }

    /// Every agent some role uses, each once.
    pub fn agents(&self) -> Vec<AgentKind> {
        let mut agents: Vec<AgentKind> = self.roles.values().map(|role| role.agent).collect();
        agents.sort();
        agents.dedup();
        agents
    }

    /// The settings of one AI role; every AI role must have them.
    pub fn role(&self, role: Role) -> Result<&RoleConfig, ConfigError> {
        self.roles.get(&role).ok_or(ConfigError::MissingRole(role))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_agent_of_the_roles_is_listed_once() {
        let config = Config::parse(
            "[roles.architect]\nagent = \"codex\"\n[roles.developer]\nagent = \"claude\"\n\
             [roles.tester]\nagent = \"codex\"\n",
        )
        .unwrap();

        assert_eq!(config.agents(), [AgentKind::Claude, AgentKind::Codex]);
    }

    #[test]
    fn the_default_config_is_valid() {
        let config = Config::parse(DEFAULT_CONFIG).unwrap();
        assert_eq!(config.max_rounds, 5);
        assert_eq!(config.agent_timeout_minutes, 30);
        for role in [
            Role::Architect,
            Role::Developer,
            Role::Tester,
            Role::Security,
        ] {
            assert_eq!(config.role(role).unwrap().agent, AgentKind::Claude);
        }
        assert_eq!(config.retro.unwrap().agent, AgentKind::Claude);
        assert_eq!(Config::parse("").unwrap().retro, None);
    }

    #[test]
    fn extra_commands_are_checked_and_only_for_a_checking_role() {
        let security = "[roles.security]\nagent = \"claude\"\n";
        let config =
            Config::parse(&format!("{security}extra_commands = [\"trivy fs\"]\n")).unwrap();
        assert_eq!(config.roles[&Role::Security].extra_commands, ["trivy fs"]);
        Config::parse(&format!("{security}extra_commands = [\"git\"]\n")).unwrap_err();
        let error =
            Config::parse("[roles.tester]\nagent = \"claude\"\nextra_commands = [\"trivy\"]\n")
                .unwrap_err();
        assert!(
            error.to_string().contains("only a role that runs checks"),
            "{error}"
        );
    }

    #[test]
    fn effort_is_a_plain_word() {
        let base = "[roles.tester]\nagent = \"claude\"\n";
        let config = Config::parse(&format!("{base}effort = \"high\"\n")).unwrap();
        assert_eq!(
            config.role(Role::Tester).unwrap().effort.as_deref(),
            Some("high")
        );
        Config::parse(&format!("{base}effort = \"high\\\" x\"\n")).unwrap_err();
        Config::parse(&format!("{base}effort = \"\"\n")).unwrap_err();
    }

    #[test]
    fn model_is_optional() {
        let config = Config::parse(
            "[roles.tester]\nagent = \"claude\"\nmodel = \"sonnet\"\n\
             [roles.developer]\nagent = \"claude\"\n",
        )
        .unwrap();
        assert_eq!(
            config.role(Role::Tester).unwrap().model.as_deref(),
            Some("sonnet")
        );
        assert_eq!(config.role(Role::Developer).unwrap().model, None);
        assert!(matches!(
            config.role(Role::Security),
            Err(ConfigError::MissingRole(Role::Security))
        ));
    }

    #[test]
    fn typos_are_errors() {
        Config::parse("max_round = 5").unwrap_err();
        Config::parse("[roles.tester]\nagnet = \"claude\"").unwrap_err();
        Config::parse("[roles.designer]\nagent = \"claude\"").unwrap_err();
    }

    #[test]
    fn the_fact_board_is_off_unless_switched_on() {
        assert!(!Config::parse("").unwrap().fact_board);
        assert!(!Config::parse(DEFAULT_CONFIG).unwrap().fact_board);
        assert!(Config::parse("fact_board = true").unwrap().fact_board);
        // The line in the template works once its `#` is removed.
        let on = DEFAULT_CONFIG.replace("# fact_board = true", "fact_board = true");
        assert!(Config::parse(&on).unwrap().fact_board);
    }

    #[test]
    fn a_project_without_a_scenario_is_software() {
        assert_eq!(Config::parse("").unwrap().scenario, Scenario::Software);
        assert_eq!(
            Config::parse(DEFAULT_CONFIG).unwrap().scenario,
            Scenario::Software
        );
    }

    #[test]
    fn an_unknown_scenario_is_refused_with_the_names_to_use() {
        let error = Config::parse("scenario = \"sales\"").unwrap_err();
        assert!(error.to_string().contains("`software`"), "{error}");
    }

    #[test]
    fn a_role_outside_the_scenario_is_refused() {
        let error = Config::parse("[roles.human]\nagent = \"claude\"").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("[roles.human] is not a role of the software scenario"),
            "{error}"
        );
    }

    #[test]
    fn an_unknown_agent_is_refused_with_the_names_to_use() {
        let error = Config::parse("[roles.tester]\nagent = \"gemini-cli\"").unwrap_err();
        assert!(error.to_string().contains("\"antigravity\""), "{error}");
        let error = Config::parse("[roles.tester]\nagent = \"codex+deepseek\"").unwrap_err();
        assert!(error.to_string().contains("use \"dsh\""), "{error}");
    }
}
