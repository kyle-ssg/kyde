#![deny(missing_docs)]
//! Kyde's on-disk configuration + persistence, all JSON under `~/.config/kyde` (XDG-aware).
//! Pure Rust, no GUI — three independent stores:
//! - [`keymap`] — the keybinding preset + per-action overrides,
//! - [`plugins`] — the installed language-pack list,
//! - [`projects`] — the recent-projects list for the landing view,
//! - [`history`] — the local-history settings (enabled/retention/throttle),
//! - [`agents`] — the Agents view's spaces/worktrees + start command + tab cleanup,
//! - [`claude_usage`] — the record of Kyde's own Claude calls, and their share of your week.

/// Agents-view layout + start command + idle-tab cleanup ([`agents::AgentsCfg`]).
pub mod agents;
/// The Claude Code hook that reports agent state to Kyde ([`claude_hooks::install`]).
pub mod claude_hooks;
/// Folder trust in Claude Code's own config, for Scratch ([`claude_trust::apply`]).
pub mod claude_trust;
/// Kyde's own Claude calls: their record and their share of your week ([`claude_usage::record`]).
pub mod claude_usage;
/// Local-history settings ([`history::HistoryCfg`]).
pub mod history;
/// Keybinding preset + overrides ([`keymap::Keymap`]).
pub mod keymap;
/// Installed language-pack list ([`plugins::Plugins`]).
pub mod plugins;
/// Recent-projects list ([`projects::Recents`]).
pub mod projects;
/// Shared JSON config-file persistence (XDG dir + generic load/save).
pub mod store;
/// Times as Unix seconds ([`time::iso_secs`]).
pub mod time;
/// Where the menus live on Linux: a menu bar or the ☰ button ([`window::WindowCfg`]).
#[cfg(target_os = "linux")]
pub mod window;
