//! What happens when a form is sent (Enter or its OK button) or closed.

use std::path::Path;

use harness_core::config::projects;
use harness_core::plugins;

use crate::ui::message::Message;
use crate::ui::Form;
use crate::{App, Purpose};

impl App {
    /// OK in the open form.
    pub(crate) fn submit(&mut self) {
        let Some((purpose, form)) = self.form.take() else {
            return;
        };
        let result = match &purpose {
            Purpose::NewProject(path) => self.create_project(&path.clone(), &form),
            Purpose::ConnectGitHub(path) => {
                let name = match form.value(0) {
                    "" => projects::name_of(path),
                    name => name.to_string(),
                };
                self.connect_github(path.clone(), &name, form.is_checked(1));
                Ok(())
            }
            Purpose::InitFolder(path) => projects::init(path)
                .map(|_| self.open(path))
                .map_err(|e| e.to_string()),
            Purpose::Model | Purpose::AcpCommand | Purpose::AcpProfile(_) => {
                self.set_role_text(&purpose, &form)
            }
            Purpose::NewSkill => self.create_skill(&form),
            Purpose::RestoreSkill(name) => self.restore_skill(&name.clone()),
            Purpose::McpServer(old) => self.save_mcp(old.as_deref(), &form),
            Purpose::RemoveMcp(name) => self.remove_mcp(&name.clone()),
            Purpose::Secret => self.save_secret(&form),
            Purpose::McpSearch => {
                self.search_registry(form.value(0));
                Ok(())
            }
            Purpose::RemovePlugin(name) => self.remove_plugin(&name.clone()),
            Purpose::AllowPlugin {
                name,
                hooks,
                servers,
                give,
            } => {
                let (name, give) = (name.clone(), *give);
                self.allow_plugin(&name, *hooks, *servers).map(|()| {
                    if let Some(role) = give {
                        self.give_plugin(&name, role);
                    }
                })
            }
            Purpose::PluginSearch => {
                if let Some(view) = self.plugins.as_mut().and_then(|p| p.catalog.as_mut()) {
                    view.query = form.value(0).trim().to_string();
                    view.row = 0;
                }
                Ok(())
            }
            Purpose::AddCatalog => {
                let source = form.value(0).trim().to_string();
                if source.is_empty() {
                    Err(self.tr.t("plugins.catalog_empty_field").to_string())
                } else {
                    self.start_catalog_add(source);
                    Ok(())
                }
            }
            Purpose::RemoveCatalog(name) => self.remove_catalog(&name.clone()),
            Purpose::ApplyUpdate(prepared) => {
                self.apply_plugin_update(prepared);
                Ok(())
            }
            Purpose::ApplyProposals(dir, ids) => self.apply_proposals(dir, ids),
            Purpose::AllowCommand => self.allow_command(form.value(0), true),
            Purpose::DisallowCommand => self.allow_command(form.value(0), false),
            Purpose::GenerateRetro
            | Purpose::PlanEval
            | Purpose::ShowEval
            | Purpose::EvalReport
            | Purpose::RunEval => self.submit_retro(&purpose, &form),
            Purpose::RunAgentCommand {
                name,
                action,
                command,
            } => {
                self.run_agent_command(name, *action, command.clone());
                Ok(())
            }
            Purpose::UpdateHarness => {
                self.run_harness_update();
                Ok(())
            }
            Purpose::InstallTool { name, command } => {
                self.tool_install = Some((name, command.clone()));
                Ok(())
            }
            Purpose::Remove(path) => self.remove_project(&path.clone()),
            Purpose::StopNow => {
                self.confirm_stop_now();
                Ok(())
            }
        };
        if let Err(error) = result {
            // Keep the form open with the problem, so nothing typed is lost.
            let mut form = form;
            form.error = Some(error);
            self.form = Some((purpose, form));
        }
    }

    /// Lines typed on the Roles tab: the model, the ACP agent's command or a
    /// role's ACP profile (whose error keeps the form open).
    fn set_role_text(&mut self, purpose: &Purpose, form: &Form) -> Result<(), String> {
        let Some(roles) = &mut self.roles else {
            return Ok(());
        };
        match purpose {
            Purpose::AcpCommand => roles.set_acp_command(form.value(0)),
            Purpose::AcpProfile(role) => {
                return roles
                    .set_acp_profile(*role, form.value(0), form.value(1))
                    .map_err(|problem| problem.text(&self.tr));
            }
            _ => roles.set_model(form.value(0)),
        }
        Ok(())
    }

    /// Forgets the plugin catalog `name` and refreshes the views that show catalogs.
    fn remove_catalog(&mut self, name: &str) -> Result<(), String> {
        let home = self
            .home
            .clone()
            .ok_or_else(|| self.tr.t("errors.no_home").to_string())?;
        plugins::ops::remove_catalog(&home, name).map_err(|e| e.to_string())?;
        self.reload_catalog_views();
        self.message = Some(Message::info(
            self.tr.f("plugins.catalog_removed", &[("name", &name)]),
        ));
        Ok(())
    }

    /// Removes `path` from the project list; when it is the open project, closes it.
    fn remove_project(&mut self, path: &Path) -> Result<(), String> {
        let result = self.projects.update(|list| list.remove(path), &self.tr);
        if self.project.as_deref() == Some(path) {
            self.project = None;
            self.tasks = None;
            self.roles = None;
            self.skills = None;
            self.mcp = None;
            self.plugins = None;
            self.retro = None;
        }
        result?;
        self.message = Some(Message::info(self.tr.t("projects.removed")));
        Ok(())
    }

    /// Closes the open form without its OK; a new plugin version that was
    /// waiting for it is dropped.
    pub(crate) fn close_form(&mut self) {
        if let Some((Purpose::ApplyUpdate(prepared), _)) = self.form.take() {
            plugins::ops::discard(&prepared);
            self.message = Some(Message::info(self.tr.t("plugins.update_dropped")));
        }
    }
}
