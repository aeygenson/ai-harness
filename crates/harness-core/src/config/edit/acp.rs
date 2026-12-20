//! Writing `[acp]` into `harness.toml`: how to start the agent that roles
//! with `agent = "acp"` run, and each role's own profile (`[acp.roles.*]`).

use toml_edit::{DocumentMut, Item, Table};

use super::mcp::set_map;
use super::{finish, set_list, set_text, EditError};
use crate::config::{AcpConfig, AcpRoleConfig};

/// Sets `[acp]`: the program, its arguments and the role profiles; `None`
/// removes the section. Unchanged entries keep their comments.
pub fn set_acp(text: &str, acp: Option<&AcpConfig>) -> Result<String, EditError> {
    let mut doc: DocumentMut = text.parse()?;
    let Some(acp) = acp else {
        doc.remove("acp");
        return finish(&doc);
    };
    let acp_table = sub_table(doc.as_table_mut(), "acp")?;
    set_text(acp_table, "command", Some(&acp.command));
    set_list(acp_table, "args", &acp.args);
    if acp.roles.is_empty() {
        acp_table.remove("roles");
        return finish(&doc);
    }
    let roles_table = sub_table(acp_table, "roles")?;
    // `[acp.roles]` itself holds only tables, so it is not written on its own.
    roles_table.set_implicit(true);
    let gone: Vec<String> = roles_table
        .iter()
        .map(|(name, _)| name.to_string())
        .filter(|name| !acp.roles.keys().any(|role| role.as_str() == name))
        .collect();
    for name in gone {
        roles_table.remove(&name);
    }
    for (role, profile) in &acp.roles {
        set_profile(sub_table(roles_table, role.as_str())?, profile);
    }
    finish(&doc)
}

/// Writes one role's profile into its table.
fn set_profile(table: &mut Table, profile: &AcpRoleConfig) {
    set_text(table, "command", profile.command.as_deref());
    set_list(table, "args", &profile.args);
    set_map(table, "env", &profile.env);
}

/// The table `key` inside `parent`, made if it is not there.
fn sub_table<'t>(parent: &'t mut Table, key: &str) -> Result<&'t mut Table, EditError> {
    parent
        .entry(key)
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_mut()
        .ok_or_else(|| EditError::NotATable(key.into()))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::config::Config;
    use crate::task::handoff::Role;

    #[test]
    fn the_command_is_written_and_comments_stay() {
        let text = "# my settings\nmax_rounds = 5\n";
        let acp = AcpConfig {
            command: "opencode".into(),
            args: vec!["acp".into()],
            roles: BTreeMap::new(),
        };

        let text = set_acp(text, Some(&acp)).unwrap();

        assert!(text.starts_with("# my settings\n"), "{text}");
        assert_eq!(Config::parse(&text).unwrap().acp, Some(acp));
        let removed = set_acp(&text, None).unwrap();
        assert_eq!(Config::parse(&removed).unwrap().acp, None);
    }

    #[test]
    fn role_profiles_are_written_changed_and_removed() {
        let profile = AcpRoleConfig {
            env: BTreeMap::from([("OPENCODE_CONFIG".to_string(), "/c/read.json".to_string())]),
            ..AcpRoleConfig::default()
        };
        let mut acp = AcpConfig {
            command: "opencode".into(),
            args: vec!["acp".into()],
            roles: BTreeMap::from([(Role::Architect, profile)]),
        };

        let text = set_acp("", Some(&acp)).unwrap();

        assert!(text.contains("[acp.roles.architect]"), "{text}");
        assert!(!text.contains("[acp.roles]\n"), "{text}");
        assert_eq!(Config::parse(&text).unwrap().acp.as_ref(), Some(&acp));

        acp.roles = BTreeMap::from([(
            Role::Developer,
            AcpRoleConfig {
                command: Some("/bin/dev".into()),
                ..AcpRoleConfig::default()
            },
        )]);
        let changed = set_acp(&text, Some(&acp)).unwrap();

        assert!(!changed.contains("architect"), "{changed}");
        assert_eq!(Config::parse(&changed).unwrap().acp.as_ref(), Some(&acp));

        acp.roles.clear();
        let none = set_acp(&changed, Some(&acp)).unwrap();
        assert!(!none.contains("roles"), "{none}");
    }
}
