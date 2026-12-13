//! Context-menu row icon, keyed off the row label (so call sites stay `item("…")`).

use gpui::prelude::*;
use gpui::{div, px, Div};
use kyde_theme as theme;

/// A subtle full-width separator between context-menu groups (a hairline with a little
/// vertical breathing room). Uses `bg_light`, NOT `divider` — the menu panel itself is
/// `bg_mid`, and `divider` is the same colour as `bg_mid`, so a `divider` line is invisible
/// against it. Chain nothing — just `.child(menu_divider())`.
pub fn menu_divider() -> Div {
    div().h(px(1.0)).my_1().mx_2().bg(theme::get().bg_light)
}

/// Icon path for a context-menu row. Tolerates a leading "✓ " and trailing "…". `None` → no
/// icon (still reserves the slot so labels line up).
pub fn menu_icon(label: &str) -> Option<&'static str> {
    let l = label.trim_start_matches("✓ ").trim_end_matches('…').trim();
    Some(match l {
        "Commit" => "icons/git-commit.svg",
        "Rollback" => "icons/rotate-ccw.svg",
        "Fetch" => "icons/arrow-down-to-line.svg",
        "Pull" => "icons/arrow-down.svg",
        "Push" => "icons/arrow-up.svg",
        "New File" => "icons/file-plus.svg",
        // "New ▸" flyout items (File / Scratch File / Directory).
        "File" => "icons/file-lines.svg",
        "Scratch File" => "icons/file-clock.svg",
        "Directory" => "icons/folder.svg",
        "Rename" => "icons/pencil.svg",
        "Save As" => "icons/save.svg",
        "Delete" => "icons/trash.svg",
        "Cut" => "icons/scissors.svg",
        "Copy" => "icons/copy.svg",
        "Paste" => "icons/clipboard.svg",
        "Local History" => "icons/file-clock.svg",
        "Git History" => "icons/history.svg",
        "Reveal in Finder" | "Reveal in File Manager" => "icons/folder.svg",
        "View Diff" | "Show Diff" => "icons/file-lines.svg",
        // The in-window app menu (off macOS; its items come from the menu bar's).
        "Open" => "icons/folder.svg",
        "Recent Projects" => "icons/history.svg",
        "Plugins" => "icons/layers.svg",
        "What's New" => "icons/info.svg",
        "Clear Data & Restart" => "icons/eraser.svg",
        "Quit Kyde" => "icons/x.svg",
        // Agents view: a worktree row / one of its tabs.
        "Pin" | "Pin Worktree" => "icons/pin.svg",
        "Unpin" | "Unpin Worktree" => "icons/pin-off.svg",
        // Agents view: a project's `…` (and the sidebar's ▾ of tabs that don't fit) / a
        // group header.
        "Issues" => "icons/circle-dot.svg",
        "Pull Requests" => "icons/git-pull-request.svg",
        "CI" => "icons/circle-play.svg",
        "Watch Pull Requests" => "icons/eye.svg",
        "New Group" => "icons/folder-plus.svg",
        "Add Project" => "icons/plus.svg",
        "Continue Cloud Session" => "icons/cloud.svg",
        "Remove Group" | "Remove from Group" => "icons/x.svg",
        _ if l.starts_with("Move to") => "icons/folder.svg",
        _ if l.starts_with("Close") => "icons/x.svg",
        _ if l.starts_with("Compare") => "icons/git-branch.svg",
        _ => return None,
    })
}
