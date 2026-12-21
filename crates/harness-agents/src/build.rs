//! Builds the agents that `harness.toml` asks for: each role's agent with its
//! model, MCP servers and plugins, and the `[retro]` agent. The command line
//! and the TUI both start roles with these functions.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use harness_core::config::{AgentKind, Config};
use harness_core::mcp::{McpServer, McpServers};
use harness_core::plugins::{Plugin, Plugins};
use harness_core::retro::suggest;
use harness_core::task::handoff::Role;

use crate::adapters::dsh::Provider;
use crate::install::catalog;
use crate::install::credentials::{self, Secret};
use crate::role_settings::RoleSettings;
use crate::{Acp, Antigravity, AnyAgent, ClaudeCode, Codex, Cursor, Dsh, Gemini, Muse, Team};

/// Why an agent cannot be built, in words for the user: a missing login or a
/// broken setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildError(pub String);

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BuildError {}

fn problem(text: impl Into<String>) -> BuildError {
    BuildError(text.into())
}

/// The team from harness.toml: each role of the project's scenario gets the
/// agent, model, MCP servers and plugins set there. Asks each agent for its `--version` (for the steps'
/// manifests), so the programs run once briefly.
pub fn build_team(config: &Config, project_dir: &Path) -> Result<Team, BuildError> {
    let dir = credentials::default_dir().ok_or_else(|| problem("HOME is not set"))?;
    let servers = McpServers::load(config, |name| crate::mcp::oauth::mcp_secret(&dir, name))
        .map_err(|e| problem(e.to_string()))?;
    let plugins = Plugins::load(project_dir, config).map_err(|e| problem(e.to_string()))?;
    let mut team = Team::new();
    for &role in config.scenario.roles() {
        let settings = config.role(role).map_err(|e| problem(e.to_string()))?;
        let agent = build_agent(
            config,
            &AgentChoice {
                who: &format!("{role:?}"),
                agent: settings.agent,
                model: settings.model.as_deref(),
                effort: settings.effort.as_deref(),
                role,
                extra_commands: &settings.extra_commands,
            },
            servers.for_role(role),
            plugins.for_role(role),
        )?;
        team = team.with(role, agent);
    }
    Ok(team.with_versions(catalog::versions(&config.agents())))
}

/// The `[retro]` agent: the read-only rules of the security role, and no MCP
/// servers or plugins.
pub fn retro_agent(config: &Config) -> Result<AnyAgent, BuildError> {
    let Some(settings) = &config.retro else {
        return Err(problem(
            "harness.toml has no [retro] section; add\n[retro]\nagent = \"claude\"",
        ));
    };
    build_agent(
        config,
        &AgentChoice {
            who: "[retro]",
            agent: settings.agent,
            model: settings.model.as_deref(),
            effort: settings.effort.as_deref(),
            role: suggest::RULES_OF,
            extra_commands: &[],
        },
        Vec::new(),
        Vec::new(),
    )
}

/// Which agent to build, and for whom.
#[derive(Debug)]
pub struct AgentChoice<'a> {
    /// For error messages: `Tester` or `[retro]`.
    pub who: &'a str,
    /// Which agent program runs the role.
    pub agent: AgentKind,
    /// The model to ask for; `None` keeps the agent's own default.
    pub model: Option<&'a str>,
    /// The reasoning effort to ask for; `None` keeps the agent's own default.
    pub effort: Option<&'a str>,
    /// The role whose rules the agent gets.
    pub role: Role,
    /// The user's extra check commands for this role (`extra_commands`);
    /// empty for the `[retro]` agent, which only reads.
    pub extra_commands: &'a [String],
}

/// Builds the agent `choice` names, with the role's model, effort, MCP
/// servers and plugins. Fails with a message for the user when the agent's
/// login is missing.
pub fn build_agent(
    config: &Config,
    choice: &AgentChoice,
    servers: Vec<McpServer>,
    plugins: Vec<Plugin>,
) -> Result<AnyAgent, BuildError> {
    let dir = credentials::default_dir().ok_or_else(|| problem("HOME is not set"))?;
    // Codex starts MCP servers and reads keys through this same program.
    let harness = std::env::current_exe()
        .map_err(|e| problem(format!("cannot find the harness program: {e}")))?;
    let settings = role_settings(config, choice, &harness, servers, plugins);
    match choice.agent {
        AgentKind::Claude => Ok(AnyAgent::Claude(ClaudeCode::new(
            claude_token(&dir)?,
            settings,
        ))),
        AgentKind::Codex => {
            let codex = Codex::new(codex_login(&dir)?, settings).with_launcher(&harness);
            Ok(AnyAgent::Codex(codex))
        }
        AgentKind::Antigravity => Ok(AnyAgent::Antigravity(Antigravity::new(
            antigravity_login(&dir)?,
            settings,
        ))),
        AgentKind::Dsh => dsh_agent(&dir, choice, Provider::DeepSeek, settings),
        AgentKind::DshNvidia => dsh_agent(&dir, choice, Provider::Nvidia, settings),
        AgentKind::Cursor => {
            cursor_login(&dir)?;
            Ok(AnyAgent::Cursor(Cursor::new(settings)))
        }
        AgentKind::Muse => {
            check_muse_effort(choice)?;
            muse_login(&dir)?;
            Ok(AnyAgent::Muse(Muse::new(settings)))
        }
        AgentKind::Gemini => Ok(AnyAgent::Gemini(Gemini::new(gemini_login(&dir)?, settings))),
        AgentKind::Acp => {
            let Some(acp) = &config.acp else {
                return Err(problem(format!(
                    "{} uses agent \"acp\", but harness.toml has no [acp] section; add\n\
                     [acp]\ncommand = \"opencode\"\nargs = [\"acp\"]",
                    choice.who
                )));
            };
            Ok(AnyAgent::Acp(Acp::new(acp, settings)))
        }
    }
}

/// The settings every agent gets: the role's model and effort from `choice`,
/// its MCP servers (through the harness's bridge), plugins and extra
/// commands (from `choice`), and the time
/// limit from `harness.toml`.
fn role_settings(
    config: &Config,
    choice: &AgentChoice,
    harness: &Path,
    servers: Vec<McpServer>,
    plugins: Vec<Plugin>,
) -> RoleSettings {
    let role = choice.role;
    let mut settings = RoleSettings::default()
        .with_timeout(Duration::from_secs(config.agent_timeout_minutes * 60))
        .with_mcp_servers(role, crate::launcher::with_bridge(servers, harness))
        .with_plugins(role, plugins);
    if !choice.extra_commands.is_empty() {
        settings = settings.with_extra_commands(role, choice.extra_commands.to_vec());
    }
    if let Some(model) = choice.model {
        settings = settings.with_model(role, model);
    }
    if let Some(effort) = choice.effort {
        settings = settings.with_effort(role, effort);
    }
    settings
}

/// The Claude token the Agents tab («Sign in») saved.
fn claude_token(dir: &Path) -> Result<Secret, BuildError> {
    credentials::load_token(dir, "claude")
        .map_err(|_missing| problem("no Claude token saved; sign in on the Agents tab first"))
}

/// The folder with Codex's saved `auth.json`.
fn codex_login(dir: &Path) -> Result<PathBuf, BuildError> {
    let auth_dir = dir.join("codex");
    if auth_dir.join("auth.json").exists() {
        Ok(auth_dir)
    } else {
        Err(problem(
            "no Codex login saved; sign in on the Agents tab first",
        ))
    }
}

/// The `HOME` Antigravity was logged in with.
fn antigravity_login(dir: &Path) -> Result<PathBuf, BuildError> {
    let auth_dir = dir.join("antigravity");
    if auth_dir.join(".gemini/antigravity-cli").is_dir() {
        Ok(auth_dir)
    } else {
        Err(problem(
            "no Antigravity login saved; sign in on the Agents tab first",
        ))
    }
}

/// The `HOME` Gemini CLI was signed in with.
fn gemini_login(dir: &Path) -> Result<PathBuf, BuildError> {
    if credentials::has_login(dir, AgentKind::Gemini) {
        Ok(dir.join("gemini"))
    } else {
        Err(problem(
            "no Gemini login saved; sign in on the Agents tab first",
        ))
    }
}

/// Did the user sign in to Cursor on the Agents tab? Cursor keeps the login itself.
fn cursor_login(dir: &Path) -> Result<(), BuildError> {
    if credentials::has_login(dir, AgentKind::Cursor) {
        Ok(())
    } else {
        Err(problem(
            "not signed in to Cursor; sign in on the Agents tab first",
        ))
    }
}

/// Did the user sign in to Muse Code on the Agents tab? Muse keeps the login itself.
fn muse_login(dir: &Path) -> Result<(), BuildError> {
    if credentials::has_login(dir, AgentKind::Muse) {
        Ok(())
    } else {
        Err(problem(
            "not signed in to Muse Code; sign in on the Agents tab first",
        ))
    }
}

/// Muse Code takes only its own effort words (`none` and `ultra` are left
/// out, see the adapter); anything else is refused before it runs.
fn check_muse_effort(choice: &AgentChoice) -> Result<(), BuildError> {
    use crate::adapters::muse::EFFORTS;
    match choice.effort {
        Some(effort) if !EFFORTS.contains(&effort) => Err(problem(format!(
            "{} uses muse with effort {effort:?}; use one of {}",
            choice.who,
            EFFORTS.join(", ")
        ))),
        _ => Ok(()),
    }
}

/// dsh on `provider`'s API with its saved key, after checking the effort.
fn dsh_agent(
    dir: &Path,
    choice: &AgentChoice,
    provider: Provider,
    settings: RoleSettings,
) -> Result<AnyAgent, BuildError> {
    check_dsh_effort(choice, provider)?;
    let key = api_key(dir, provider)?;
    Ok(AnyAgent::Dsh(Dsh::new(provider, key, settings)))
}

/// dsh knows only a few effort words for each provider, and none with NVIDIA;
/// anything else is refused before it runs.
fn check_dsh_effort(choice: &AgentChoice, provider: Provider) -> Result<(), BuildError> {
    let efforts = provider.efforts();
    match choice.effort {
        Some(effort) if efforts.is_empty() => Err(problem(format!(
            "{} uses {} with effort {effort:?}, but its models take no effort level; \
             remove `effort`",
            choice.who,
            provider.agent()
        ))),
        Some(effort) if !efforts.contains(&effort) => Err(problem(format!(
            "{} uses {} with effort {effort:?}; use one of {}",
            choice.who,
            provider.agent(),
            efforts.join(", ")
        ))),
        _ => Ok(()),
    }
}

/// The API key of a dsh `provider`: one in the shell wins; otherwise the one
/// the Agents tab («Sign in») saved.
fn api_key(dir: &Path, provider: Provider) -> Result<Secret, BuildError> {
    credentials::load_api_key(dir, provider).map_err(|_missing| {
        problem(format!(
            "no {provider} API key saved; sign in on the Agents tab first"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(agent: AgentKind, effort: &str) -> AgentChoice<'_> {
        AgentChoice {
            who: "Tester",
            agent,
            model: None,
            effort: Some(effort),
            role: Role::Tester,
            extra_commands: &[],
        }
    }

    #[test]
    fn a_roles_extra_commands_reach_its_settings_but_not_the_retro_agent() {
        let config = Config::parse(harness_core::config::DEFAULT_CONFIG).unwrap();
        let extra = ["trivy fs".to_string()];
        let security = AgentChoice {
            role: Role::Security,
            extra_commands: &extra,
            ..choice(AgentKind::Claude, "high")
        };
        let settings = role_settings(&config, &security, Path::new("h"), vec![], vec![]);
        assert_eq!(settings.extra_commands(Role::Security), extra);

        let retro = AgentChoice {
            role: suggest::RULES_OF,
            ..choice(AgentKind::Claude, "high")
        };
        let settings = role_settings(&config, &retro, Path::new("h"), vec![], vec![]);
        assert_eq!(
            settings.extra_commands(Role::Security),
            Vec::<String>::new()
        );
    }

    #[test]
    fn each_dsh_provider_takes_only_its_own_levels() {
        check_dsh_effort(&choice(AgentKind::Dsh, "max"), Provider::DeepSeek).unwrap();
        let error =
            check_dsh_effort(&choice(AgentKind::Dsh, "medium"), Provider::DeepSeek).unwrap_err();
        assert!(error.0.contains("off, low, high, max"), "{error}");
        // NVIDIA's API in dsh ignores levels, so none is accepted.
        let error =
            check_dsh_effort(&choice(AgentKind::DshNvidia, "off"), Provider::Nvidia).unwrap_err();
        assert!(error.0.contains("Tester uses dsh+nvidia"), "{error}");
        assert!(error.0.contains("take no effort level"), "{error}");
        let no_level = AgentChoice {
            effort: None,
            ..choice(AgentKind::DshNvidia, "")
        };
        check_dsh_effort(&no_level, Provider::Nvidia).unwrap();
    }

    #[test]
    fn muse_takes_only_its_own_levels() {
        check_muse_effort(&choice(AgentKind::Muse, "xhigh")).unwrap();
        // Left behind by another agent, or a level Muse does not use as chosen.
        for effort in ["none", "ultra", "off"] {
            let error = check_muse_effort(&choice(AgentKind::Muse, effort)).unwrap_err();
            assert!(error.0.contains("Tester uses muse"), "{error}");
        }
        let no_level = AgentChoice {
            effort: None,
            ..choice(AgentKind::Muse, "")
        };
        check_muse_effort(&no_level).unwrap();
    }
}
