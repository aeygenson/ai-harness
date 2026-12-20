//! The Roles tab: which agent, model and effort level each role runs on, and
//! which skills, MCP servers and plugins it gets.
//!
//! `tab.rs` holds the tab's state, loading and saving; the other files add to
//! the same `RolesTab` by topic: `acp.rs` (the ACP agent's command and the
//! roles' profiles), `choice.rs` (agent, model and level),
//! `events.rs` (the rows and the keys and mouse on them), `draw.rs` and
//! `lines.rs` (drawing).

mod acp;
mod choice;
mod draw;
mod events;
mod lines;
mod tab;

pub(crate) use tab::{Action, RolesTab};
