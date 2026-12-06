//! Signing in to an MCP server on the web in the browser, and out again
//! (`harness mcp login` and `harness mcp logout`).

use std::sync::mpsc;

use crate::ui::message::Message;
use crate::App;

impl App {
    /// Signs in to the web server `name` in the background: the browser
    /// opens, and the answer comes in `tick`.
    pub(super) fn start_sign_in(&mut self, name: &str) {
        let url = self
            .roles
            .as_ref()
            .and_then(|r| r.servers().get(name))
            .and_then(|s| s.url.clone());
        let (Some(url), Some(home), Some(mcp)) = (url, &self.home, &mut self.mcp) else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let (signer, dir, server) = (self.signer, home.join("credentials"), name.to_string());
        std::thread::spawn(move || {
            let _ = tx.send(signer(&dir, &server, url.trim()));
        });
        mcp.signing = Some(name.to_string());
        self.message = Some(Message::info(
            self.tr.f("mcp.sign_in_started", &[("name", &name)]),
        ));
        self.signing = Some((name.to_string(), rx));
    }

    /// Forgets the sign-in of the web server `name` (as `harness mcp logout`):
    /// the agents get no token for it until the user signs in again.
    pub(super) fn sign_out(&mut self, name: &str) {
        let Some(home) = &self.home else {
            return;
        };
        let result = harness_agents::mcp::oauth::logout(&home.join("credentials"), name);
        self.message = Some(match result {
            Ok(()) => Message::info(self.tr.f("mcp.signed_out", &[("name", &name)])),
            Err(error) => Message::error(
                self.tr
                    .f("mcp.sign_out_failed", &[("name", &name), ("error", &error)]),
            ),
        });
    }
}
