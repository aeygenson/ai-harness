//! Keyboard input: hot keys, typing into forms, pasting, and the folder browser.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::footer::StatusView;
use crate::tabs::mcp::McpTab;
use crate::tabs::plugins::PluginsTab;
use crate::tabs::projects::picker::FolderButton;
use crate::tabs::roles::RolesTab;
use crate::tabs::tasks::TasksTab;
use crate::ui::keys;
use crate::ui::message::Message;
use crate::ui::ButtonId;
use crate::{App, Tab};

impl App {
    /// Pasted text goes to the open form, the new folder name, or the message box.
    pub(crate) fn on_paste(&mut self, text: &str) {
        if let Some((_, form)) = &mut self.form {
            text.chars()
                .filter(|c| !c.is_control())
                .for_each(|c| form.type_char(c));
        } else if let Some(name) = self.browser.as_mut().and_then(|(_, b)| b.naming.as_mut()) {
            name.extend(text.chars().filter(|c| !c.is_control()));
        } else if self.tab == Tab::Tasks && self.browser.is_none() {
            if let Some(tasks) = &mut self.tasks {
                tasks.paste(text);
            }
        }
    }

    /// A key while the message is being written: every key is text, except
    /// the ones below. `false` when no message is being written.
    fn typing_key(&mut self, key: KeyEvent) -> bool {
        if self.tab != Tab::Tasks {
            return false;
        }
        let Some(tasks) = self.tasks.as_mut().filter(|t| t.typing()) else {
            return false;
        };
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match (key.code, keys::latin(key.code)) {
            // Enter is a new line; these send.
            (_, KeyCode::Char('s')) if control => self.press(ButtonId::Send),
            (KeyCode::Enter, _) if control || alt => self.press(ButtonId::Send),
            // As in many terminal programs, Ctrl+U removes the text.
            (_, KeyCode::Char('u')) if control => tasks.clear_input(),
            // Other Ctrl and Alt keys are not text.
            _ if control || alt => {}
            (code, _) => tasks.on_key(code),
        }
        true
    }

    /// One key press: Ctrl+C quits, the folder browser or a form gets it first.
    pub(crate) fn on_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        let quit_warned = std::mem::take(&mut self.quit_warned);
        if self.window_key(key.code) {
            return;
        }
        if self.typing_key(key) {
            return;
        }
        // Hot keys work with a Russian keyboard layout too: the Russian letter on
        // the Q key is read as q (see `keys::latin`).
        let code = keys::latin(key.code);
        let unsaved = self.roles.as_ref().is_some_and(RolesTab::changed);
        let running = self.tasks.as_ref().is_some_and(TasksTab::is_running)
            || self.generating()
            || self.github_job.is_some();
        // A message written but not sent is not thrown away by one key.
        let unsent = self
            .tasks
            .as_ref()
            .is_some_and(|t| !t.input.trim().is_empty());
        match code {
            KeyCode::Esc if self.status_view == StatusView::Open => {
                self.status_view = StatusView::OneLine;
            }
            KeyCode::Esc if self.tasks.as_ref().is_some_and(|t| t.menu.is_some()) => {
                if let Some(tasks) = &mut self.tasks {
                    tasks.menu = None;
                }
            }
            KeyCode::Esc
                if self.tab == Tab::Tasks
                    && self.tasks.as_ref().is_some_and(|t| t.zoom.is_some()) =>
            {
                if let Some(tasks) = &mut self.tasks {
                    tasks.zoom = None;
                }
            }
            KeyCode::Char('q') | KeyCode::Esc if running => {
                let key = if self.generating() {
                    "retro.quit_running"
                } else if self.github_job.is_some() {
                    "projects.github_wait"
                } else {
                    "tasks.quit_running"
                };
                self.message = Some(Message::error(self.tr.t(key)));
            }
            KeyCode::Esc
                if self.tab == Tab::Roles
                    && self.roles.as_ref().is_some_and(RolesTab::in_details) =>
            {
                if let Some(roles) = &mut self.roles {
                    roles.on_key(KeyCode::Esc, &self.tr);
                }
            }
            KeyCode::Esc
                if self.tab == Tab::Mcp && self.mcp.as_ref().is_some_and(McpTab::in_catalog) =>
            {
                if let Some(mcp) = &mut self.mcp {
                    mcp.catalog = None;
                }
            }
            KeyCode::Esc
                if self.tab == Tab::Plugins
                    && self.plugins.as_ref().is_some_and(PluginsTab::in_catalog) =>
            {
                if let Some(plugins) = &mut self.plugins {
                    plugins.catalog_key(KeyCode::Esc);
                }
            }
            KeyCode::Char('q') | KeyCode::Esc if unsaved && !quit_warned => {
                self.quit_warned = true;
                self.message = Some(Message::error(self.tr.t("roles.unsaved_quit")));
            }
            KeyCode::Char('q') | KeyCode::Esc if unsent && !quit_warned => {
                self.quit_warned = true;
                self.message = Some(Message::error(self.tr.t("tasks.unsent_quit")));
            }
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Char('L') | KeyCode::F(2) => self.press(ButtonId::Language),
            KeyCode::Char('T') | KeyCode::F(3) => self.press(ButtonId::Theme),
            KeyCode::Char('H' | '?') | KeyCode::F(1) => self.splash.open = true,
            KeyCode::Char('M') | KeyCode::F(4) => self.toggle_status(),
            KeyCode::Char(c @ '1'..='8') => {
                let index = usize::from(c as u8 - b'1');
                // A pinned window has one tab less, so `8` opens nothing there.
                if let Some(&(tab, _)) = self.tabs().get(index) {
                    self.show(tab);
                }
            }
            KeyCode::Char('r') | KeyCode::F(5) => self.reload_all(),
            code => self.tab_key(code),
        }
    }

    /// Keys while a form is open: Esc closes it, Enter sends it, others are typing.
    fn form_key(&mut self, code: KeyCode) {
        let Some((_, form)) = &mut self.form else {
            return;
        };
        match code {
            KeyCode::Esc => self.close_form(),
            KeyCode::Enter => self.submit(),
            KeyCode::Tab | KeyCode::Down => form.next_field(),
            KeyCode::Backspace => form.backspace(),
            KeyCode::Char(c) => form.key_char(c),
            _ => {}
        }
    }

    /// Reads every open tab again from disk (r or F5).
    pub(crate) fn reload_all(&mut self) {
        if let Some(tasks) = &mut self.tasks {
            tasks.reload();
        }
        // Unsaved changes are not thrown away by a reload.
        if let Some(roles) = self.roles.as_mut().filter(|r| !r.changed()) {
            roles.reload();
        }
        if let Some(skills) = &mut self.skills {
            skills.reload();
        }
        if let Some(retro) = self.retro.as_mut().filter(|r| !r.is_generating()) {
            retro.reload();
        }
        if let Some(mcp) = &mut self.mcp {
            mcp.reload();
        }
        if let (Some(plugins), Some(roles)) = (&mut self.plugins, &self.roles) {
            plugins.reload(roles);
        }
        self.reload_catalog_views();
        self.projects.reload(&self.tr);
        if self.tab == Tab::Projects {
            self.projects.refresh();
        }
    }

    /// A window over the tabs (the start window, the folder browser, a form)
    /// gets the key first; `false` when none is open.
    fn window_key(&mut self, code: KeyCode) -> bool {
        if self.splash.open {
            self.splash_key(code);
        } else if self.browser.is_some() {
            self.browser_key(code);
        } else if self.form.is_some() {
            self.form_key(code);
        } else {
            return false;
        }
        true
    }

    /// Keys while the folder browser is open.
    fn browser_key(&mut self, code: KeyCode) {
        let Some((_, browser)) = &mut self.browser else {
            return;
        };
        if let Some(name) = &mut browser.naming {
            match code {
                KeyCode::Esc => browser.naming = None,
                KeyCode::Enter => browser.create(&self.tr),
                KeyCode::Backspace => {
                    name.pop();
                }
                KeyCode::Char(c) => name.push(c),
                _ => {}
            }
            return;
        }
        match keys::latin(code) {
            KeyCode::Esc => self.browser = None,
            KeyCode::Up | KeyCode::Char('k') => browser.move_by(-1),
            KeyCode::Down | KeyCode::Char('j') => browser.move_by(1),
            KeyCode::PageUp => browser.move_by(-10),
            KeyCode::PageDown => browser.move_by(10),
            KeyCode::Enter | KeyCode::Right => browser.open_selected(),
            KeyCode::Backspace | KeyCode::Left => browser.up(),
            KeyCode::Char('n') => browser.naming = Some(String::new()),
            KeyCode::Char('.') => browser.toggle_hidden(),
            KeyCode::Char('c') => self.press(ButtonId::Folder(FolderButton::Choose)),
            _ => {}
        }
    }
}
