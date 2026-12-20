//! The ACP agent on the Roles tab: the common command (`[acp]`) and the
//! selected role's own profile (`[acp.roles.<role>]`): its own command and
//! extra environment variables, such as the path of its own settings file.

use std::collections::BTreeMap;

use ratatui::text::Line;

use harness_core::config::{AcpConfig, AcpRoleConfig};
use harness_core::task::handoff::Role;
use harness_core::text;

use super::tab::RolesTab;
use crate::ui::i18n::I18n;
use crate::ui::theme;

/// How much of the ACP command or a profile is shown: it comes from
/// `harness.toml`, which anyone could have edited, so a very long line is cut
/// rather than trusted.
const ACP_SHOWN: usize = 120;

/// The lines of one clickable setting: an empty line, a heading, the value and a hint.
type Drawn = [(Option<usize>, Line<'static>); 4];

impl RolesTab {
    /// The `acp` agent's command as one line: the program and its arguments.
    pub(super) fn acp_line(&self) -> Option<String> {
        self.acp.as_ref().map(|acp| words(&acp.command, &acp.args))
    }

    /// Sets the `acp` agent's command from one typed line: the first word is
    /// the program, the others its arguments (no quotes: a word with a space
    /// is not possible here). An empty line removes `[acp]`; the roles'
    /// profiles stay while there is a command.
    pub fn set_acp_command(&mut self, line: &str) {
        let mut words = line.split_whitespace().map(str::to_string);
        let roles = self.acp.take().map_or_default(|acp| acp.roles);
        self.acp = words.next().map(|command| AcpConfig {
            command,
            args: words.collect(),
            roles,
        });
    }

    /// The role's own command and its variables, each as one line for the
    /// form (`NAME=value` separated by spaces); empty when it has none.
    pub(super) fn profile_lines(&self, role: Role) -> (String, String) {
        let profile = self.acp.as_ref().and_then(|acp| acp.roles.get(&role));
        let Some(profile) = profile else {
            return (String::new(), String::new());
        };
        let command = profile
            .command
            .as_ref()
            .map_or_default(|command| words(command, &profile.args));
        let env: Vec<String> = profile
            .env
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        (command, env.join(" "))
    }

    /// Sets `role`'s profile from the two typed lines; both empty removes it.
    /// Lines that are still what [`Self::profile_lines`] gave leave the
    /// profile as it is: a value with a space, written by hand in
    /// `harness.toml`, would not survive splitting on spaces.
    ///
    /// # Errors
    /// Without `[acp]`, or with a variable that is not `NAME=value`, a bad
    /// name or a key.
    pub fn set_acp_profile(
        &mut self,
        role: Role,
        command: &str,
        env: &str,
    ) -> Result<(), ProfileProblem> {
        if self.profile_lines(role) == (command.to_string(), env.to_string()) {
            return Ok(());
        }
        let Some(acp) = &mut self.acp else {
            return Err(ProfileProblem::NoCommand);
        };
        let mut words = command.split_whitespace().map(str::to_string);
        let mut profile = AcpRoleConfig {
            command: words.next(),
            args: words.collect(),
            env: BTreeMap::new(),
        };
        for pair in env.split_whitespace() {
            let Some((name, value)) = pair.split_once('=') else {
                return Err(ProfileProblem::NotNameValue(pair.to_string()));
            };
            profile.env.insert(name.to_string(), value.to_string());
        }
        profile.check(role).map_err(ProfileProblem::Refused)?;
        if profile == AcpRoleConfig::default() {
            acp.roles.remove(&role);
        } else {
            acp.roles.insert(role, profile);
        }
        Ok(())
    }

    /// The common command of the ACP agent, or the selected role's profile
    /// when `profile` is set: a heading, the clickable value and a hint.
    pub(super) fn acp_lines(&self, profile: bool, index: usize, tr: &I18n) -> Drawn {
        let (heading, shown, hint) = if profile {
            (
                "roles.acp_profile",
                self.profile_shown(tr),
                "roles.acp_profile_hint",
            )
        } else {
            let shown = self
                .acp_line()
                .unwrap_or_else(|| tr.t("roles.acp_none").to_string());
            ("roles.acp_command", shown, "roles.acp_hint")
        };
        let shown = text::safe_line(&shown, ACP_SHOWN);
        [
            (None, Line::default()),
            (None, Line::styled(tr.t(heading).to_string(), theme::bold())),
            (Some(index), Line::from(format!("  {shown}"))),
            (None, Line::styled(tr.t(hint).to_string(), theme::dim())),
        ]
    }

    /// The selected role's profile as one line.
    fn profile_shown(&self, tr: &I18n) -> String {
        let (command, env) = self.who().map_or_default(|role| self.profile_lines(role));
        match (command.is_empty(), env.is_empty()) {
            (true, true) => tr.t("roles.acp_profile_none").to_string(),
            (true, false) => env,
            (false, true) => command,
            (false, false) => format!("{command} · {env}"),
        }
    }
}

/// Why a typed profile was not taken; shown in the form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileProblem {
    /// There is no common `[acp]` command yet.
    NoCommand,
    /// A word of the variables line without `=`.
    NotNameValue(String),
    /// The check of `harness.toml` refused it; its text says why.
    Refused(String),
}

impl ProfileProblem {
    /// The problem in the user's language.
    pub fn text(&self, tr: &I18n) -> String {
        match self {
            Self::NoCommand => tr.t("roles.acp_profile_no_command").to_string(),
            Self::NotNameValue(word) => tr.f("roles.acp_profile_not_pair", &[("word", word)]),
            Self::Refused(why) => why.clone(),
        }
    }
}

/// A program and its arguments as one line.
fn words(command: &str, args: &[String]) -> String {
    let mut words = vec![command.to_string()];
    words.extend(args.iter().cloned());
    words.join(" ")
}
