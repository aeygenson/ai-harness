//! Agent adapters: how to run each console agent for one role.
//! The mock, Claude Code, Codex CLI, Antigravity CLI, Gemini CLI, `DeepSeek` Harness, Cursor CLI,
//! Muse Code and any agent that speaks the Agent Client Protocol.
//!
//! Layout: `adapters/` holds one file per agent, `mcp/` the MCP tools that run outside a
//! role (check, OAuth sign-in, the web bridge, the registry), and `install/` the agent
//! catalog, saved logins and model lists. The single files are shared by all of them;
//! `github` runs the GitHub CLI; `triage` starts the user's own agent to find
//! out why a task went wrong; `drill` pulls the harness's brakes on purpose to
//! check that they work.

pub mod adapters;
pub mod agent_home;
pub mod build;
pub mod drill;
pub mod eval;
pub mod github;
pub mod install;
pub mod launcher;
pub mod mcp;
pub mod process;
pub mod role_settings;
pub mod team;
pub mod triage;

pub use adapters::acp::Acp;
pub use adapters::antigravity::Antigravity;
pub use adapters::claude::ClaudeCode;
pub use adapters::codex::Codex;
pub use adapters::cursor::Cursor;
pub use adapters::dsh::Dsh;
pub use adapters::gemini::Gemini;
pub use adapters::mock::{MockAgent, MockStep};
pub use adapters::muse::Muse;
pub use team::{AnyAgent, Team};
