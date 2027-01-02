//! Kyde — fast native macOS git commit/diff tool, `IntelliJ` "Commit Changes" style.
//!
//! Features: changed-files tree + side-by-side diff, per-hunk stage/revert chevrons,
//! editable commit message, folder browse with a real syntax-highlighted editor,
//! a fuzzy "Go to File" finder (Cmd+Shift+O), a configurable keymap with `WebStorm`
//! and `VSCode` presets, and a re-accessible onboarding / keymap picker.
//!
//! Lints (unwrap/expect deny, `clippy::pedantic`) are configured centrally in
//! `[workspace.lints]` (Cargo.toml) and opted into via `[lints] workspace = true`.

// ── core shell ──
// The Agents view's pure model. Ungated so its tests always run, but only the
// `terminal`-gated view code uses it.
#[cfg(all(feature = "terminal", unix))]
mod agent_cli;
#[cfg(all(feature = "terminal", unix))]
mod agent_host;
#[cfg_attr(not(feature = "terminal"), allow(dead_code))]
mod agents;
mod app;
mod divider;
#[cfg(all(feature = "terminal", unix))]
mod plugin_host;
#[cfg(all(feature = "terminal", unix))]
mod pr_cli;
// Always compiled (so its unit tests run in any feature set), but only *used* behind the
// `terminal` feature — allow dead code when that's off.
#[cfg_attr(not(feature = "terminal"), allow(dead_code))]
mod term_panel;
// `TermPanel` is ungated — `TermState.panel` is always compiled (see `TermState`), so e.g.
// `switch_mode` can reset it without a cfg. `ToggleAction` is only used by the gated glue.
use term_panel::TermPanel;
#[cfg(feature = "terminal")]
use term_panel::ToggleAction;
mod render;
pub(crate) use divider::{full_island_w, hist_split_w, Divider, DIFF_GUTTER_W, HIST_BRANCHES_W};
// Reusable, app-agnostic UI toolkit (its own crate). Aliased to `ui` (so `ui::tree::item`
// resolves) and glob-re-exported so call sites use `btn_primary`/`file_badge`/… unqualified.
pub(crate) use app::{
    CONTENT_MIN_QUERY, CONTENT_SEARCH_DEBOUNCE, DIR_WALK_CAP, FINDER_RESULT_CAP,
    SCROLL_CONTEXT_ROWS, STATUS_REFRESH_DEBOUNCE,
};
pub(crate) use kyde_ui as ui;
pub(crate) use kyde_ui::{
    badge_inner, btn_primary, btn_primary_state, btn_secondary, btn_secondary_state, checkbox_box,
    file_badge, lerp_rgb, menu_icon, scrollbar_thumb, tab_pill,
};

// ── per-feature views (impl Kyde blocks; see src/views/) ──
mod views;
pub(crate) use views::chrome;
pub(crate) use views::{nav_keys, ImagePane, ImageZoom, MenuEntry, NavTarget};

// ── gpui-coupled widgets; re-aliased so `editor::`/`mdview::`/… paths stay unchanged ──
mod widgets;
use widgets::editor;
use widgets::mdview;
#[cfg(feature = "remote-images")]
use widgets::remote_img;
#[cfg(feature = "terminal")]
use widgets::terminal;

// ── small OS utilities ──
mod platform;
#[cfg(feature = "terminal")]
use platform::alert;
#[cfg(unix)]
use platform::instance;
use platform::{clipboard as os_clipboard, scratch, shellcmd};

// ── workspace crates, aliased back to their old module names ──
use kyde_config::keymap;
use kyde_config::plugins;
use kyde_config::projects;
use kyde_diff as diff;
use kyde_git as git;
use kyde_markdown as markdown;
use kyde_syntax as highlight;
use kyde_theme as theme;
use kyde_tree as tree;
use kyde_update as update;

use diff::{FileDiff, HunkKind};
use editor::{CodeEditor, EditorEvent};
use fuzzy_matcher::skim::SkimMatcherV2;
use fuzzy_matcher::FuzzyMatcher;
use git::{ChangedFile, FileStatus, Repo};
use gpui::PathPromptOptions;
use gpui::{
    actions, div, prelude::*, px, svg, App, Application, Bounds, Context, Entity, FocusHandle,
    Focusable, FontWeight, KeyBinding, Menu, MenuItem, MouseButton, Pixels, Point, ScrollHandle,
    SharedString, Window, WindowBounds, WindowOptions,
};
use highlight::Lang;
use keymap::{Keymap, Preset};
use plugins::Plugins;
use projects::Recents;
use std::path::PathBuf;

// Configurable app actions (keystrokes come from the keymap config).
actions!(
    kyde,
    [
        GoToFile,
        FindInFiles,
        SaveFile,
        SaveFileAs,
        DoCommit,
        OpenKeymap,
        ModeCommit,
        ModeBrowse,
        Actions,
        NewScratch,
        SortLines,
        SortKeys,
        Reformat,
        NavBack,
        NavForward,
        EscapeKey,
        ConfirmKey,
        ToggleTerminal,
        NewTerminalTab,
        CloseTerminalTab,
        ClearTerminal,
        TerminalEnter,
        TerminalBackspace,
        TerminalEscape,
        TerminalCopy,
        TerminalPaste,
        TerminalFind,
        TerminalPrevPrompt,
        TerminalNextPrompt,
        DeleteFile,
        CloseTab,
        DiffNextChange,
        DiffPrevChange,
        CopyFiles,
        CutFiles,
        PasteFiles,
        GitPush,
        GitPull
    ]
);
// Context-menu keyboard navigation (fixed keys, context "ContextMenu" — the open panel).
actions!(
    kyde_menu_nav,
    [
        MenuUp,
        MenuDown,
        MenuLeft,
        MenuRight,
        MenuConfirm,
        MenuDismiss
    ]
);
// File-finder navigation (fixed keys, context "FileFinder").
actions!(
    kyde_finder,
    [FinderUp, FinderDown, FinderConfirm, FinderClose]
);
// In-editor find / replace (cmd-f / cmd-r, plus cmd-g navigation).
actions!(
    kyde_find,
    [
        FindInFile,
        ReplaceInFile,
        FindNext,
        FindPrev,
        CloseFind,
        ReplaceOne,
        ReplaceAll,
        FindSwitchField
    ]
);
// The Agents view's shortcuts (configurable; bound in its "Agents" key context).
actions!(
    kyde_agents,
    [
        AgentNext,
        AgentPrev,
        AgentAttention,
        AgentTabNext,
        AgentTabPrev,
        AgentNewWorktree,
        AgentRename,
        AgentScrollback,
        AgentClearConversation,
        AgentToggleSidebar,
        AgentToggleCode
    ]
);

/// Jump to the Nth worktree in the Agents sidebar (⌃1…⌃9). Carries the number, so it's a
/// derived `Action`.
#[derive(Clone, PartialEq, Default, Debug, gpui::Action)]
#[action(namespace = kyde_agents, no_json)]
struct AgentJump(usize);

// Native menu bar actions.
actions!(
    kyde_menu,
    [
        Quit,
        ToggleFps,
        ClearData,
        OpenPlugins,
        OpenProject,
        OpenChangelog,
        RevealFile
    ]
);

// The Linux menu bar's keys (`views::menu_bar`): F10 opens the first menu (the ☰ menu where
// the menus sit behind the button).
#[cfg(target_os = "linux")]
actions!(kyde_menu_bar, [MenuKey]);

/// Open the menu bar's Nth menu (Alt + its title's underlined letter). Carries the index, so
/// it's a derived `Action`.
#[cfg(target_os = "linux")]
#[derive(Clone, PartialEq, Default, Debug, gpui::Action)]
#[action(namespace = kyde_menu_bar, no_json)]
struct MenuBarOpen(usize);

/// The native macOS menu bar: the app menu (Settings/Plugins/Quit) + a File menu with
/// "Open…" and a live "Recent Projects" submenu. Rebuilt whenever recents change (startup +
/// each `open_project`) so the recent list stays current.
fn app_menus(recents: &Recents) -> Vec<Menu> {
    let recent_items: Vec<gpui::MenuItem> = recents
        .paths
        .iter()
        .take(15)
        .map(|p| {
            gpui::MenuItem::action(
                projects::name_of(p),
                OpenRecentProject(p.to_string_lossy().into_owned()),
            )
        })
        .collect();
    let mut file_items = vec![MenuItem::action("Open…", OpenProject)];
    if !recent_items.is_empty() {
        file_items.push(MenuItem::separator());
        file_items.push(MenuItem::submenu(Menu {
            name: "Recent Projects".into(),
            items: recent_items,
        }));
    }
    file_items.extend(open_file_items());
    vec![
        Menu {
            name: "Kyde".into(),
            items: vec![
                MenuItem::action("Settings…", OpenKeymap),
                MenuItem::action("Plugins…", OpenPlugins),
                MenuItem::action("What's New…", OpenChangelog),
                MenuItem::action("Toggle FPS Monitor", ToggleFps),
                MenuItem::separator(),
                MenuItem::action("Clear Data & Restart…", ClearData),
                MenuItem::separator(),
                MenuItem::action("Quit Kyde", Quit),
            ],
        },
        Menu {
            name: "File".into(),
            items: file_items,
        },
    ]
}

/// The File menu's items for the open file. Greyed out while no file is open: their actions
/// are only listened for while there is one (`render`).
fn open_file_items() -> [MenuItem; 3] {
    [
        MenuItem::separator(),
        MenuItem::action("Save As…", SaveFileAs),
        MenuItem::action(views::REVEAL_IN_FILES, RevealFile),
    ]
}

/// Dock-tile menu action: open a specific recent project by its path. Carries
/// data, so it's a derived `Action` rather than a unit struct from `actions!`.
#[derive(Clone, PartialEq, Default, Debug, gpui::Action)]
#[action(namespace = kyde, no_json)]
struct OpenRecentProject(String);

/// Build the macOS Dock right-click menu: a "Recent Projects" submenu
/// (WebStorm-style), most-recent first. Empty when there are no recents.
/// Rebuilt on startup and whenever a project opens, so it stays current.
fn dock_menu(recents: &Recents) -> Vec<gpui::MenuItem> {
    let items: Vec<gpui::MenuItem> = recents
        .paths
        .iter()
        .take(15)
        .map(|p| {
            gpui::MenuItem::action(
                projects::name_of(p),
                OpenRecentProject(p.to_string_lossy().into_owned()),
            )
        })
        .collect();
    if items.is_empty() {
        return Vec::new();
    }
    vec![gpui::MenuItem::submenu(gpui::Menu {
        name: "Recent Projects".into(),
        items,
    })]
}

/// The menu bar's titles on Linux, in order; `menu_bar_menus` fills them.
#[cfg(target_os = "linux")]
const MENU_BAR: [&str; 3] = ["File", "View", "Help"];

/// A menu bar title's access key (Alt + it opens the menu): its first letter.
#[cfg(target_os = "linux")]
fn menu_bar_access_key(title: &str) -> char {
    title
        .chars()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// The menus of the menu bar on Linux (`views::menu_bar`): the macOS menu bar's items, laid
/// out the way Linux IDEs do — the app menu's Settings, Plugins, Clear Data and Quit join
/// File, the FPS monitor is under View and What's New under Help. Same items and actions
/// (`menu_bar_holds_every_menu_bar_item` keeps the two in step).
#[cfg(target_os = "linux")]
fn menu_bar_menus(recents: &Recents) -> Vec<Menu> {
    let [file, view, help] = MENU_BAR;
    let mut file_items = vec![MenuItem::action("Open…", OpenProject)];
    // The "Recent Projects" submenu (none without recents), as in the macOS File menu.
    let recent = dock_menu(recents);
    if !recent.is_empty() {
        file_items.push(MenuItem::separator());
        file_items.extend(recent);
    }
    file_items.extend(open_file_items());
    file_items.extend([
        MenuItem::separator(),
        MenuItem::action("Settings…", OpenKeymap),
        MenuItem::action("Plugins…", OpenPlugins),
        MenuItem::separator(),
        MenuItem::action("Clear Data & Restart…", ClearData),
        MenuItem::separator(),
        MenuItem::action("Quit Kyde", Quit),
    ]);
    vec![
        Menu {
            name: file.into(),
            items: file_items,
        },
        Menu {
            name: view.into(),
            items: vec![MenuItem::action("Toggle FPS Monitor", ToggleFps)],
        },
        Menu {
            name: help.into(),
            items: vec![MenuItem::action("What's New…", OpenChangelog)],
        },
    ]
}

/// Read what Shift + each symbol key types on the active keyboard layout
/// (`platform::keyboard_layout`, off the UI thread: it may ask the X server or `gsettings`),
/// hand it to the keymap and re-bind every shortcut from the saved keymap.
#[cfg(target_os = "linux")]
fn learn_keyboard_layout(cx: &mut App) {
    let active = cx.keyboard_layout().name().to_string();
    let read = cx
        .background_executor()
        .spawn(async move { platform::keyboard_layout::shifted_map(&active) });
    cx.spawn(async move |cx| {
        let map = read.await;
        cx.update(|cx| {
            keymap::set_layout_shifted(map);
            apply_keymap(cx, &Keymap::load().0);
        })
        .ok();
    })
    .detach();
}

/// The keys that step a find bar to the next / previous match, as its tooltips show them —
/// the in-editor find binds them below, and the terminal's find shares them.
pub(crate) const FIND_STEP_KEYS: (&str, &str) = if cfg!(target_os = "macos") {
    ("↩ / ⌘G", "⇧↩ / ⇧⌘G")
} else {
    ("Enter / F3", "Shift+Enter / Shift+F3")
};

/// Clear and (re)apply all key bindings from a keymap config.
fn apply_keymap(cx: &mut App, km: &Keymap) {
    cx.clear_key_bindings();
    editor::bind_keys(cx);
    mdview::bind_keys(cx);
    // Lists, trees + popup lists: ↑↓←→ ⏎ space ⇧F10 ⎋ (issue #81).
    ui::nav::bind_nav_keys(cx);
    cx.bind_keys([
        KeyBinding::new("up", FinderUp, Some("FileFinder")),
        KeyBinding::new("down", FinderDown, Some("FileFinder")),
        KeyBinding::new("enter", FinderConfirm, Some("FileFinder")),
        KeyBinding::new("escape", FinderClose, Some("FileFinder")),
        KeyBinding::new("up", MenuUp, Some("ContextMenu")),
        KeyBinding::new("down", MenuDown, Some("ContextMenu")),
        KeyBinding::new("left", MenuLeft, Some("ContextMenu")),
        KeyBinding::new("right", MenuRight, Some("ContextMenu")),
        KeyBinding::new("enter", MenuConfirm, Some("ContextMenu")),
        KeyBinding::new("space", MenuConfirm, Some("ContextMenu")),
        KeyBinding::new("escape", MenuDismiss, Some("ContextMenu")),
    ]);
    bind_app(cx, km, "go_to_file", GoToFile);
    bind_app(cx, km, "find_in_files", FindInFiles);
    bind_app(cx, km, "save", SaveFile);
    bind_app(cx, km, "save_as", SaveFileAs);
    bind_app(cx, km, "commit", DoCommit);
    bind_app(cx, km, "mode_commit", ModeCommit);
    bind_app(cx, km, "mode_browse", ModeBrowse);
    bind_app(cx, km, "open_keymap", OpenKeymap);
    bind_app(cx, km, "actions", Actions);
    bind_app(cx, km, "new_scratch", NewScratch);
    bind_app(cx, km, "sort_lines", SortLines);
    bind_app(cx, km, "sort_keys", SortKeys);
    bind_app(cx, km, "reformat", Reformat);
    bind_app(cx, km, "nav_back", NavBack);
    bind_app(cx, km, "nav_forward", NavForward);
    bind_app(cx, km, "push", GitPush);
    bind_app(cx, km, "pull", GitPull);
    bind_agents(cx, km, "agent_next", AgentNext);
    bind_agents(cx, km, "agent_prev", AgentPrev);
    bind_agents(cx, km, "agent_attention", AgentAttention);
    bind_agents(cx, km, "agent_tab_next", AgentTabNext);
    bind_agents(cx, km, "agent_tab_prev", AgentTabPrev);
    bind_agents(cx, km, "agent_new_worktree", AgentNewWorktree);
    bind_agents(cx, km, "agent_rename", AgentRename);
    bind_agents(cx, km, "agent_scrollback", AgentScrollback);
    bind_agents(cx, km, "agent_clear_conversation", AgentClearConversation);
    bind_agents(cx, km, "agent_toggle_sidebar", AgentToggleSidebar);
    // Kyde-wide, not just the Agents view: it flips back from a worktree's code too.
    bind_app(cx, km, "agent_toggle_code", AgentToggleCode);
    // ⌃1…⌃9: the Nth worktree in the sidebar (fixed keys). Off macOS Ctrl+digit is the ⌘1 /
    // ⌘9 view switch, so the jump takes Alt+digit, the Linux tab-switch key.
    let jump = if cfg!(target_os = "macos") {
        "ctrl"
    } else {
        "alt"
    };
    cx.bind_keys(
        (1..=9).map(|n| KeyBinding::new(&format!("{jump}-{n}"), AgentJump(n), Some("Agents"))),
    );
    // Escape: close any open modal, else cancel the Commit view (fixed key).
    cx.bind_keys([KeyBinding::new("escape", EscapeKey, Some("Kyde"))]);
    // Enter: confirm the open confirmation dialog (currently the Delete overlay) —
    // IDE default-button behavior. No dialog open → no-op. "Kyde" context, so the
    // editors/finder/terminal keep their own Enter.
    cx.bind_keys([KeyBinding::new("enter", ConfirmKey, Some("Kyde"))]);
    // Backspace: delete the selected Browse-tree file/folder (fixed key). Bound to the
    // "Kyde" context, NOT globally, so the deeper editor/commit-box/terminal Backspace
    // bindings win whenever one of those is focused — this only fires at the app root.
    // ⌘⌫ deletes too (issue #61 — Finder's delete shortcut; muscle memory says both work).
    // Safe at the root: the editor binds cmd-backspace to DeleteToHome in its own deeper
    // context, so this only fires when no editor/terminal is focused.
    cx.bind_keys([
        KeyBinding::new("backspace", DeleteFile, Some("Kyde")),
        KeyBinding::new("secondary-backspace", DeleteFile, Some("Kyde")),
    ]);
    // File-tree cut/copy/paste (issue #67). Scoped to the "Kyde" root, so the deeper
    // "CodeEditor" copy/cut/paste bindings win whenever an editor is focused — these only
    // fire at the app root (a tree row selected, no editor focused).
    cx.bind_keys([
        KeyBinding::new("secondary-c", CopyFiles, Some("Kyde")),
        KeyBinding::new("secondary-x", CutFiles, Some("Kyde")),
        KeyBinding::new("secondary-v", PasteFiles, Some("Kyde")),
    ]);
    // Jump between diff changes (Alt+↓ / Alt+↑). Global so they fire while the diff editor is
    // focused; no-op when no diff is showing.
    cx.bind_keys([
        KeyBinding::new("alt-down", DiffNextChange, None),
        KeyBinding::new("alt-up", DiffPrevChange, None),
    ]);
    // Standard quit shortcut (not user-configurable).
    cx.bind_keys([KeyBinding::new("secondary-q", Quit, None)]);
    // The Linux menu bar (`views::menu_bar`): F10 opens its first menu (or the ☰ menu), Alt +
    // a title's underlined letter opens that menu. In a terminal both stay the shell's (htop
    // and mc quit on F10, Alt+F / Alt+B move by word).
    #[cfg(target_os = "linux")]
    {
        let access = |title: &str| format!("alt-{}", menu_bar_access_key(title));
        cx.bind_keys([KeyBinding::new("f10", MenuKey, Some("Kyde"))]);
        cx.bind_keys(
            MENU_BAR
                .iter()
                .enumerate()
                .map(|(i, title)| KeyBinding::new(&access(title), MenuBarOpen(i), Some("Kyde"))),
        );
        #[cfg(feature = "terminal")]
        cx.bind_keys(
            std::iter::once("f10".to_string())
                .chain(MENU_BAR.iter().map(|title| access(title)))
                .map(|k| KeyBinding::new(&k, gpui::NoAction, Some("Terminal"))),
        );
    }
    // Close the active editor tab (standard ⌘W; not user-configurable). Global (no context) so
    // it fires no matter what's focused — editor, tree, commit box, terminal.
    cx.bind_keys([KeyBinding::new("secondary-w", CloseTab, None)]);
    // Toggle the bottom terminal panel (fixed key, IDE-standard); ⌘T = new tab while the
    // terminal is focused (scoped to its key context so it doesn't shadow elsewhere).
    #[cfg(feature = "terminal")]
    let term = |key: &str| format!("{TERMINAL_MOD}-{key}");
    // ⌘K clears the terminal; "Terminal" context (depth) beats the "Kyde"-scoped commit. Linux
    // leaves Clear unbound: Ctrl+L / Ctrl+U already clear in the shell, and Ctrl+Shift+K stays
    // Push (the WebStorm preset) even with the terminal focused.
    #[cfg(all(
        feature = "terminal",
        not(any(target_os = "linux", target_os = "freebsd"))
    ))]
    cx.bind_keys([KeyBinding::new(&term("k"), ClearTerminal, Some("Terminal"))]);
    #[cfg(feature = "terminal")]
    cx.bind_keys([
        KeyBinding::new("ctrl-`", ToggleTerminal, None),
        KeyBinding::new(&term("t"), NewTerminalTab, Some("Terminal")),
        // ⌘W closes the active terminal tab when the terminal is focused (iTerm-style);
        // scoped to "Terminal" so it shadows the editor-tab ⌘W (`CloseTab`).
        KeyBinding::new(&term("w"), CloseTerminalTab, Some("Terminal")),
        // Enter / backspace / escape are app shortcuts in "Kyde". gpui
        // dispatches binding ACTIONS *before* on_key_down and an action stops propagation by
        // default, so on_key_down never runs once a binding matches — meaning a no-op here would
        // swallow the key (nothing reaches the PTY). So these route to actions whose handlers
        // (on TerminalView) write the raw byte to the shell, exactly like the editor binds
        // backspace to its own buffer action. The "Terminal" context (depth) shadows "Kyde".
        KeyBinding::new("enter", TerminalEnter, Some("Terminal")),
        KeyBinding::new("backspace", TerminalBackspace, Some("Terminal")),
        // ⌘⌫ is DeleteFile in "Kyde" (issue #61); in the terminal it must act as a plain
        // backspace, not delete the tree-selected file out from under a typing user.
        KeyBinding::new("secondary-backspace", TerminalBackspace, Some("Terminal")),
        KeyBinding::new("escape", TerminalEscape, Some("Terminal")),
        // ⌘C / ⌘V copy and paste in the terminal — the root binds them to the file tree's
        // copy / paste, which would swallow them.
        KeyBinding::new(&term("c"), TerminalCopy, Some("Terminal")),
        KeyBinding::new(&term("v"), TerminalPaste, Some("Terminal")),
        // ⌘↑ / ⌘↓ jump between the prompts you sent an agent (Terminal.app's mark keys).
        KeyBinding::new(&term("up"), TerminalPrevPrompt, Some("Terminal")),
        KeyBinding::new(&term("down"), TerminalNextPrompt, Some("Terminal")),
    ]);
    // In-editor find / replace (fixed keys). ⌘G / ⇧⌘G cycle the matches on macOS; elsewhere
    // that is F3 / Shift+F3 (both IDE keymaps on Linux), and Ctrl+Shift+G is the VS Code
    // keymap's Commit view.
    let (next, prev) = if cfg!(target_os = "macos") {
        ("cmd-g", "cmd-shift-g")
    } else {
        ("f3", "shift-f3")
    };
    cx.bind_keys([
        KeyBinding::new("secondary-f", FindInFile, None),
        KeyBinding::new("secondary-r", ReplaceInFile, None),
        KeyBinding::new(next, FindNext, None),
        KeyBinding::new(prev, FindPrev, None),
        KeyBinding::new("escape", CloseFind, Some("FindBar")),
        KeyBinding::new("enter", FindNext, Some("FindBar")),
        KeyBinding::new("shift-enter", FindPrev, Some("FindBar")),
        // After the editor's Tab = Indent, which ties on depth (later wins). Single-line
        // inputs don't handle Indent, so without this Tab typed a literal tab into the query.
        KeyBinding::new("tab", FindSwitchField, Some("FindBar")),
        KeyBinding::new("shift-tab", FindSwitchField, Some("FindBar")),
    ]);
    // ⌘F (Ctrl+Shift+F elsewhere — Ctrl+F is the shell's) in a terminal searches its own
    // scrollback. After the context-less ⌘F above, which ties with it on depth (later wins).
    #[cfg(feature = "terminal")]
    cx.bind_keys([KeyBinding::new(
        &format!("{TERMINAL_MOD}-f"),
        TerminalFind,
        Some("Terminal"),
    )]);
    // In the terminal's find box ("Terminal" one level up) the context-less ⌘W / ⌘F outrank
    // the terminal's keys and would close an editor tab or open the editor's find (Ctrl+F too,
    // off macOS); these tie with them on depth instead and win as the later bindings. Off
    // macOS Ctrl+Shift+C / V copy and paste the query, not the shell's selection / clipboard.
    #[cfg(feature = "terminal")]
    {
        let in_box = Some("Terminal > CodeInput");
        cx.bind_keys([
            KeyBinding::new(&term("f"), TerminalFind, in_box),
            KeyBinding::new("secondary-f", TerminalFind, in_box),
            KeyBinding::new(&term("w"), CloseTerminalTab, in_box),
            KeyBinding::new(&term("c"), editor::Copy, in_box),
            KeyBinding::new(&term("v"), editor::Paste, in_box),
        ]);
    }
    // Off macOS the app's shortcuts are on Ctrl, and so are the shell's keys (Ctrl+C
    // interrupts, Ctrl+W rubs out a word, Ctrl+R searches history…). In a terminal, Ctrl+letter
    // goes to the shell: a `NoAction` in the "Terminal" context masks every app binding on it,
    // and the terminal's own keys take Shift instead (`TERMINAL_MOD`), like gnome-terminal.
    // Bound last, since a context-less binding (Ctrl+Q, Ctrl+W) ties on depth and the later
    // binding wins a tie.
    #[cfg(feature = "terminal")]
    if !cfg!(target_os = "macos") {
        cx.bind_keys(
            ('a'..='z')
                .map(|c| KeyBinding::new(&format!("ctrl-{c}"), gpui::NoAction, Some("Terminal"))),
        );
    }
}

/// The modifier of the terminal's own shortcuts (new / close tab, clear, copy, paste): ⌘ on
/// macOS; Ctrl+Shift elsewhere, where plain Ctrl+letter belongs to the shell.
#[cfg(feature = "terminal")]
const TERMINAL_MOD: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl-shift"
};

/// Like [`bind_app`], but only while the Agents view has focus (its "Agents" key context).
fn bind_agents<A: gpui::Action>(cx: &mut App, km: &Keymap, name: &str, action: A) {
    if let Some(k) = km.key_for(name) {
        cx.bind_keys([KeyBinding::new(
            &keymap::platform_key(&k),
            action,
            Some("Agents"),
        )]);
    }
}

fn bind_app<A: gpui::Action>(cx: &mut App, km: &Keymap, name: &str, action: A) {
    if let Some(k) = km.key_for(name) {
        // Scope to the "Kyde" root context (NOT global/None) so a deeper widget context —
        // "Terminal", "CodeEditor" — cleanly overrides the same key by dispatch depth. A
        // context-less binding gets *max* depth and would tie with (and sometimes beat) the
        // widget binding (e.g. ⌘K commit shadowing the terminal's Clear). "Kyde" is always in
        // the focus stack (the root carries it), so these still fire everywhere else.
        cx.bind_keys([KeyBinding::new(
            &keymap::platform_key(&k),
            action,
            Some("Kyde"),
        )]);
    }
}

/// Activity-rail width = button (38) + a frame-gap margin each side, so the icon sits with
/// equal gap to the window edge (left) and the island (right). The islands begin at this x.
const RAIL_W: f32 = 38.0 + theme::FRAME_GAP * 2.0;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Commit,
    Browse,
    History,
    /// The herdr-style AI workspace: spaces → worktrees → agent terminal tabs.
    Agents,
}

/// Which window hosts the find/replace bar: the main window or one of the native modals.
/// The bar renders only in its host, over the editor it searches.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FindHost {
    Main,
    Modal(ModalKind),
}

/// The two tabs of the git (Commit) view: staging working changes vs pushing committed ones.
#[derive(Clone, Copy, PartialEq)]
enum GitTab {
    Commit,
    Push,
}

/// How the history view diffs the selected commit.
#[derive(Clone, Copy, PartialEq)]
enum CompareMode {
    /// This commit vs its parent — what the commit changed (read-only).
    Before,
    /// This commit vs your working tree — editable.
    Local,
    /// The parent (before this commit) vs your working tree — editable.
    BeforeLocal,
}

impl CompareMode {
    const ALL: [CompareMode; 3] = [
        CompareMode::Before,
        CompareMode::Local,
        CompareMode::BeforeLocal,
    ];

    /// Short label for the dropdown trigger chip.
    fn label(self) -> &'static str {
        match self {
            CompareMode::Before => "Compare to previous commit",
            CompareMode::Local => "Compare with Local",
            CompareMode::BeforeLocal => "Compare before with Local",
        }
    }

    /// One-line explanation shown in the dropdown menu (clears up the taxonomy).
    fn desc(self) -> &'static str {
        match self {
            CompareMode::Before => "This commit vs its parent — what the commit changed",
            CompareMode::Local => "This commit vs your working tree — editable",
            CompareMode::BeforeLocal => {
                "The parent (before this commit) vs your working tree — editable"
            }
        }
    }

    /// Stable element-id key (independent of the display label).
    fn key(self) -> &'static str {
        match self {
            CompareMode::Before => "cmp-before",
            CompareMode::Local => "cmp-local",
            CompareMode::BeforeLocal => "cmp-before-local",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum FinderMode {
    Files,
    Actions,
    /// New Scratch File language picker (results index into `scratch::LANGS`).
    Scratch,
    /// Find in Files: full-text content search (results in `content_results`).
    Content,
}

/// One hit in the Find-in-Files content search.
#[derive(Clone)]
pub(crate) struct ContentHit {
    pub path: PathBuf,
    pub line: u32,
    pub text: String,
}

/// One entry in the Cmd+Shift+A actions palette.
#[derive(Clone, Copy)]
enum PaletteAction {
    GoToFile,
    FindInFiles,
    NewScratch,
    CommitView,
    BrowseView,
    HistoryView,
    SelectInTree,
    Rollback,
    Settings,
    SaveAs,
    RevealInFinder,
    RevealInTerminal,
    Plugins,
    Fonts,
    SortLines,
    SortKeys,
    Reformat,
    NavBack,
    NavForward,
    LocalHistory,
    ClearLocalHistory,
    Changelog,
    Push,
    Pull,
    Fetch,
}

/// Action-finder entries: (label, action, keymap-action name for the shortcut
/// chip — `""` when the action has no bindable key and so shows none).
const PALETTE: &[(&str, PaletteAction, &str)] = &[
    ("Select in File View", PaletteAction::SelectInTree, ""),
    ("Save File As…", PaletteAction::SaveAs, "save_as"),
    (views::REVEAL_IN_FILES, PaletteAction::RevealInFinder, ""),
    (
        views::REVEAL_IN_TERMINAL,
        PaletteAction::RevealInTerminal,
        "",
    ),
    ("Sort Lines", PaletteAction::SortLines, "sort_lines"),
    ("Sort Object Keys", PaletteAction::SortKeys, "sort_keys"),
    ("Reformat Code", PaletteAction::Reformat, "reformat"),
    ("Back (previous file)", PaletteAction::NavBack, "nav_back"),
    (
        "Forward (next file)",
        PaletteAction::NavForward,
        "nav_forward",
    ),
    ("Go to File", PaletteAction::GoToFile, "go_to_file"),
    ("Find in Files", PaletteAction::FindInFiles, "find_in_files"),
    ("New Scratch File", PaletteAction::NewScratch, "new_scratch"),
    (
        "Commit / Git view",
        PaletteAction::CommitView,
        "mode_commit",
    ),
    (
        "Browse / Code view",
        PaletteAction::BrowseView,
        "mode_browse",
    ),
    ("Git History (log)", PaletteAction::HistoryView, ""),
    ("Push…", PaletteAction::Push, "push"),
    ("Pull (Update Project)", PaletteAction::Pull, "pull"),
    ("Fetch", PaletteAction::Fetch, ""),
    ("Rollback changes", PaletteAction::Rollback, ""),
    ("Local History", PaletteAction::LocalHistory, ""),
    ("Clear Local History", PaletteAction::ClearLocalHistory, ""),
    ("Settings / Keymap", PaletteAction::Settings, "open_keymap"),
    ("Manage Plugins", PaletteAction::Plugins, ""),
    ("Preview Fonts", PaletteAction::Fonts, ""),
    ("What's New (Changelog)", PaletteAction::Changelog, ""),
];

/// What a right-click context menu was opened on.
#[derive(Clone)]
enum MenuTarget {
    /// A path in the Browse tree (`bool` = `is_dir`), or the open editor file.
    BrowseFile(PathBuf, bool),
    /// Right-click inside the editor pane — git commands plus the buffer ops.
    /// The bools (computed at menu-open, so the menu never parses per frame)
    /// gate the items: `.0` = selection spans ≥2 lines (Sort Lines), `.1` =
    /// caret inside a JSON/JS/TS object (Sort Object Keys), `.2` = a language
    /// Reformat Code supports.
    EditorGit(PathBuf, bool, bool, bool),
    /// A path (file or folder) in the Commit tree — `bool` = `is_dir`.
    CommitPath(PathBuf, bool),
    /// A changed file in the Rollback modal, by index into `files` (→ View Diff).
    RollbackFile(usize),
    /// A file in the Push modal, by index into `push_files` (→ View Diff).
    PushFile(usize),
    /// An open editor tab, by index into `open_tabs`.
    Tab(usize),
    /// The tab-bar overflow chooser (`▾`): a flat list of every open tab to jump to.
    TabList,
    /// The Agents sidebar's `▾`: the tabs too narrow a sidebar has no room for.
    SideTabs(Vec<SideTab>),
    /// A commit row in the History list (by index into `history.commits`) — its menu offers
    /// the same compare modes as the header dropdown.
    HistoryCompare(usize),
    /// A file row in the History changed-files tree (by index into `history.files`) — same
    /// compare modes, applied with that file kept selected.
    HistoryFile(usize),
    /// A timeline row in the Local History window — Revert This Change and After
    /// (acts on the selected row; right-click selects before opening the menu).
    LhRow,
    /// A row in the Local History changed-files panel (`bool` = `is_dir`) — revert just
    /// that file / that folder's files to their state at the selected snapshot.
    LhPath(PathBuf, bool),
    /// A branch leaf in the branch popup — offers Checkout + Merge into current.
    Branch(String),
    /// The title strip's menu button (off macOS): the menu bar's items (`app_menus`).
    AppMenu,
    /// The Nth menu of the menu bar on Linux (`menu_bar_menus`).
    #[cfg(target_os = "linux")]
    MenuBar(usize),
    /// The title bar's project crumb: the open projects and agent spaces, and Open….
    Projects,
    /// The title bar's worktree crumb: the open agent space's worktrees.
    #[cfg(feature = "terminal")]
    Worktrees,
    /// A worktree's row in the Agents sidebar — pin it (the cleanup then leaves it alone).
    AgentRow(PathBuf),
    /// A project row's `…` (or a right-click on it) in the Agents sidebar — its issues / pull
    /// requests / CI, move it to a group, rename it.
    AgentSpace(PathBuf),
    /// A group's header in the Agents sidebar — rename it, remove it.
    AgentGroup(u32),
    /// The Agents sidebar's footer ⊕ — Add Project…, New Group. Opens upward from it.
    AgentsAdd,
    /// A tab in a worktree's strip (worktree, tab id) — close it / the others / those to
    /// its right.
    #[cfg(feature = "terminal")]
    AgentTab(PathBuf, String),
    /// A worktree's strip `▾`: the tabs it has no room for, each with its title and status
    /// (as the strip last drew them) — pick one to show it.
    #[cfg(feature = "terminal")]
    AgentTabs(PathBuf, Vec<(StripTab, SharedString, agents::AgentState)>),
    /// An agent tab's model, in its pane's bottom-right corner (worktree, tab id, why it
    /// can't switch right now — found as the menu opens): the models to switch it to.
    #[cfg(feature = "terminal")]
    AgentModel(PathBuf, String, Option<&'static str>),
    /// Why one of an agent tab's quick actions can't be sent to its Claude right now.
    #[cfg(feature = "terminal")]
    AgentWhy(&'static str),
}

/// One of a worktree's strip tabs, by id: its own tab, or a background agent's.
#[cfg(feature = "terminal")]
#[derive(Clone, PartialEq, Eq, Debug)]
enum StripTab {
    Tab(String),
    Sub(String),
}

struct ContextMenu {
    at: Point<Pixels>,
    target: MenuTarget,
    /// Which flyout submenu is expanded, if any (file/editor menu — New / Git). Only one
    /// opens at a time.
    submenu: Option<Submenu>,
    /// The rows, built when the menu opened (see `views/context_menu.rs`).
    entries: Vec<MenuEntry>,
    /// Highlighted top-level row (keyboard or hover).
    hl: Option<usize>,
    /// Highlighted row inside the open submenu — `Some` once the keyboard is in it.
    sub_hl: Option<usize>,
}

/// A context-menu flyout submenu (the "New ▸" / "Git ▸" rows).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Submenu {
    New,
    Git,
    /// The Nth submenu of the in-window app menu (Recent Projects; see `chrome`).
    App(usize),
    /// The Agents ⊕'s Continue Cloud Session ▸ — the git projects to continue one in.
    #[cfg(feature = "terminal")]
    Cloud,
}

/// Snapshot of a scroll view's `(pane_w, vp_w, vp_h, max_w, max_h)` used to debounce the
/// one-frame scrollbar reframe (see `Kyde::with_scrollbars`).
pub(crate) type ScrollDims = (Pixels, Pixels, Pixels, Pixels, Pixels);

/// An in-progress scrollbar-thumb drag. Carries the `ScrollHandle` so the shared scrollbar
/// helper drives whichever view is being dragged (editor, tree, …).
#[derive(Clone)]
pub(crate) struct SbDrag {
    pub handle: ScrollHandle,
    pub horizontal: bool,
    pub start_cursor: f32,
    pub start_off: f32,
}

/// Which scrollable view a `with_scrollbars` call is for — keys its reframe-dims slot.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SbView {
    Editor,
    Tree,
    MdEditor,
    MdPreview,
    Diff,
    /// The diff's single shared horizontal scrollbar.
    DiffH,
}

/// An open "name this file" prompt (the small modal with a text input).
#[derive(Clone)]
enum NamePrompt {
    /// Create a new file inside this directory (rel path; `""` = repo root).
    NewFile(PathBuf),
    /// Create a new folder inside this directory (rel path; `""` = repo root).
    NewFolder(PathBuf),
    /// Rename this existing file (rel path) to the typed name in its own folder.
    Rename(PathBuf),
}

/// Per-project UI state stashed when switching to another open-project tab, so switching back
/// restores the project exactly as you left it (which file is open, the editor tabs, the tree
/// expansion, the active mode). The *active* project's state lives in the `Kyde` fields
/// directly; this only holds the inactive tabs' snapshots.
struct ProjectSession {
    mode: Mode,
    open_path: Option<PathBuf>,
    open_tabs: Vec<PathBuf>,
    preview_tab: Option<PathBuf>,
    selected: Option<usize>,
    expanded: std::collections::HashSet<PathBuf>,
}

/// The History (git log) view's state, grouped out of the `Kyde` god-struct into its own
/// sub-state. Defined at the crate root so its fields stay reachable from the `history`
/// feature module (exactly like `Kyde`'s own fields). Built via [`HistoryView::new`], which
/// also wires the three search boxes' live-filter subscriptions.
struct HistoryView {
    /// Revision being logged — a branch name, or "HEAD" for the current branch.
    rev: String,
    /// Path the log is scoped to (a folder/file), or `None` for the whole repo. Set when
    /// the history view is opened from a file or folder's right-click "Git History". A file
    /// is followed back across its renames (`Repo::file_log`).
    path: Option<PathBuf>,
    /// Commits shown in the log list (newest first).
    commits: Vec<git::Commit>,
    /// The `(rev, path)` that `commits` were logged for — a reload of another scope drops
    /// them at once, rather than showing them under the new scope until git answers.
    loaded: Option<(String, Option<PathBuf>)>,
    /// The in-flight log load (`reload_history`); replacing it cancels a stale one.
    load: Option<gpui::Task<()>>,
    /// The commit graph, one row per entry of `commits` (laid out when they load).
    graph: Vec<git::graph::GraphRow>,
    /// Graph column width in lanes — the widest row, capped (see `history::MAX_LANES`).
    graph_lanes: usize,
    /// Selected commit index into `commits`.
    selected: Option<usize>,
    /// Files changed by the selected commit under the current compare mode.
    files: Vec<ChangedFile>,
    /// Selected file index into `files`.
    file_selected: Option<usize>,
    /// Folder tree of `files` (right pane of the history panel).
    files_tree: tree::Tree,
    /// Expanded dirs in the history files tree.
    files_expanded: std::collections::HashSet<PathBuf>,
    /// Search box filtering the history files tree.
    files_query: Entity<CodeEditor>,
    /// Height (px) of the history bottom panel (drag the top edge to resize).
    panel_h: f32,
    /// When true the history bottom panel is minimised to just its toolbar (the header
    /// chevron toggles it), giving the diff the full height.
    panel_collapsed: bool,
    /// What the selected commit is diffed against.
    compare: CompareMode,
    /// Compare-mode dropdown open in the history view.
    compare_open: bool,
    /// Keyboard highlight in the compare-mode dropdown (index into `CompareMode::ALL`).
    compare_hl: Option<usize>,
    /// The open compare-mode dropdown's focus (it takes ↑↓ ⏎ ⎋).
    compare_focus: FocusHandle,
    /// Branch-picker dropdown open in the history view.
    branch_open: bool,
    /// Keyboard highlight in the branch dropdown (index into `history_rev_items`; reset as
    /// the search changes).
    rev_hl: Option<usize>,
    /// Local branches for the history branch picker (loaded when the dropdown opens).
    locals: Vec<String>,
    /// Remote-tracking branches for the history branch picker.
    remotes: Vec<String>,
    /// Search box filtering the history branch dropdown.
    branch_query: Entity<CodeEditor>,
    /// Search box filtering the commit list (subject / author / hash).
    commit_query: Entity<CodeEditor>,
    /// Scroll position of the commit list.
    scroll: ScrollHandle,
    /// Fraction (0..1) of the history panel width given to the commit-list pane on the left
    /// (resizable); the changed-files pane fills the rest on the right. Defaults to 2/3.
    commit_frac: f32,
    /// Keyboard focus of the commit list (↑↓ walk commits, → / ⏎ into the files pane).
    list_focus: FocusHandle,
    /// Keyboard focus of the changed-files tree (← on a top-level row returns to commits).
    files_focus: FocusHandle,
    /// The files tree's keyboard cursor when it's on a FOLDER (`None` = on the selected file).
    files_dir_cursor: Option<PathBuf>,
    /// Scroll position of the changed-files tree (keeps the keyboard cursor in view).
    files_scroll: ScrollHandle,
    /// Expanded folder keys in the branches sidebar (`branch_rows` keys). Every folder opens
    /// when the branches load, minus the ones in `branches_collapsed`.
    branches_expanded: std::collections::HashSet<String>,
    /// Folders the user collapsed in the branches sidebar — kept across reloads.
    branches_collapsed: std::collections::HashSet<String>,
}

impl HistoryView {
    /// Build the initial history state and wire the three search boxes' live-filter
    /// subscriptions (each repaints `Kyde` when its query changes while the relevant view /
    /// dropdown is active).
    fn new(cx: &mut Context<Kyde>) -> Self {
        let branch_query = cx.new(|cx| CodeEditor::single_line(cx, "Search branches…"));
        cx.subscribe(&branch_query, |this, _e, ev, cx| {
            if matches!(ev, EditorEvent::Changed) && this.history.branch_open {
                this.history.rev_hl = None;
                cx.notify();
            }
        })
        .detach();
        let commit_query = cx.new(|cx| CodeEditor::single_line(cx, "Search commits…"));
        cx.subscribe(&commit_query, |this, _e, ev, cx| {
            if matches!(ev, EditorEvent::Changed) && this.mode == Mode::History {
                cx.notify();
            }
        })
        .detach();
        let files_query = cx.new(|cx| CodeEditor::single_line(cx, "Search files…"));
        cx.subscribe(&files_query, |this, _e, ev, cx| {
            if matches!(ev, EditorEvent::Changed) && this.mode == Mode::History {
                cx.notify();
            }
        })
        .detach();
        Self {
            rev: "HEAD".to_string(),
            path: None,
            commits: Vec::new(),
            loaded: None,
            load: None,
            graph: Vec::new(),
            graph_lanes: 0,
            selected: None,
            files: Vec::new(),
            file_selected: None,
            files_tree: tree::Tree::default(),
            files_expanded: std::collections::HashSet::new(),
            files_query,
            panel_h: 320.0,
            panel_collapsed: false,
            compare: CompareMode::Local,
            compare_open: false,
            compare_hl: None,
            compare_focus: cx.focus_handle(),
            branch_open: false,
            rev_hl: None,
            locals: Vec::new(),
            remotes: Vec::new(),
            branch_query,
            commit_query,
            scroll: ScrollHandle::new(),
            commit_frac: 2.0 / 3.0,
            list_focus: cx.focus_handle(),
            files_focus: cx.focus_handle(),
            files_dir_cursor: None,
            files_scroll: ScrollHandle::new(),
            branches_expanded: std::collections::HashSet::new(),
            branches_collapsed: std::collections::HashSet::new(),
        }
    }
}

/// Settings → Keymap's shortcut editor, grouped out of the `Kyde` god-struct.
struct KeymapEditor {
    /// The action waiting for its new shortcut (`None` = not recording).
    recording: Option<&'static str>,
    /// Captures the next keystroke app-wide while recording; dropping it stops capturing.
    intercept: Option<gpui::Subscription>,
    /// One status line about the last change ("⌘⇧O moved from Go to File", …).
    note: Option<String>,
    /// Filters the shortcut table by action name or keystroke.
    query: Entity<CodeEditor>,
    /// A "Reset to <preset>" waiting for confirmation — nothing changes until it's confirmed.
    confirm: Option<Preset>,
    /// Focused while recording, so modifier presses reach the section's listener.
    focus: FocusHandle,
    /// Modifiers held right now while recording — previewed (translucent) in the row as the
    /// shortcut is built, IDE-style.
    held: gpui::Modifiers,
}

impl KeymapEditor {
    /// A closed editor; the search box repaints the Settings window as it changes.
    fn new(cx: &mut Context<Kyde>) -> Self {
        let query = cx.new(|cx| CodeEditor::single_line(cx, "Search shortcuts…"));
        cx.subscribe(&query, |this, _e, ev, cx| {
            if matches!(ev, EditorEvent::Changed) && this.settings_win.is_some() {
                cx.notify();
            }
        })
        .detach();
        Self {
            recording: None,
            intercept: None,
            note: None,
            query,
            confirm: None,
            focus: cx.focus_handle(),
            held: gpui::Modifiers::default(),
        }
    }
}

/// The branch-switcher popup's state (bottom-right status-bar chip → dropdown), grouped out
/// of the `Kyde` god-struct. Defined at the crate root so its fields stay reachable from the
/// feature modules. `current_branch` deliberately stays on `Kyde` — it's repo state read all
/// over (refresh/history/status bar), not popup UI.
struct BranchPopup {
    /// Local branch names, recency order.
    list: Vec<String>,
    /// Remote-only branches (short name, e.g. "feature-x") that have no local head yet —
    /// shown under a "Remote" section so freshly-fetched branches are checkout-able.
    remotes: Vec<String>,
    /// Whether the branch dropdown is open.
    popup_open: bool,
    /// Search / new-branch-name box (doubles as the create-branch name field).
    query: Entity<CodeEditor>,
    /// Expanded nodes in the branch tree (section keys like "sec:recent" and folder
    /// keys like "sec:local/feat").
    expanded: std::collections::HashSet<String>,
    /// Per-branch `(ahead, behind)` vs the current HEAD — the popup's count badges.
    /// Gathered in the background ON POPUP OPEN (one `rev-list` per branch), never on
    /// the render path (same pattern as the worktree popup's changed-file counts).
    counts: std::collections::HashMap<String, (usize, usize)>,
    /// Guards `counts` against a superseded gather (bumped per popup open).
    counts_gen: u64,
    /// Keyboard highlight over [New Branch, Pull, ...tree rows] (`None` until an arrow key;
    /// reset as the search changes).
    hl: Option<usize>,
    /// Scroll position of the popup's list (keeps the highlight in view).
    scroll: ScrollHandle,
}

impl BranchPopup {
    /// Build initial branch-popup state + wire the search box's live-filter subscription
    /// (repaints `Kyde` while the popup is open).
    fn new(cx: &mut Context<Kyde>) -> Self {
        let query = cx.new(|cx| CodeEditor::single_line(cx, "Search / new branch name"));
        cx.subscribe(&query, |this, _e, ev, cx| {
            if matches!(ev, EditorEvent::Changed) && this.branch.popup_open {
                this.branch.hl = None;
                cx.notify();
            }
        })
        .detach();
        Self {
            list: Vec::new(),
            remotes: Vec::new(),
            popup_open: false,
            query,
            expanded: std::collections::HashSet::new(),
            counts: std::collections::HashMap::new(),
            counts_gen: 0,
            hl: None,
            scroll: ScrollHandle::new(),
        }
    }
}

/// The worktree-switcher popup's state (status-bar chip → dropdown, next to the branch
/// chip), grouped out of the `Kyde` god-struct like `BranchPopup`. The worktree list comes
/// from the refresh snapshot (one `git worktree list` per refresh, off the UI thread); the
/// per-worktree changed-file counts are gathered only when the popup opens — one `git
/// status` per linked worktree, never on the render path.
struct WorktreePopup {
    /// Whether the dropdown is open.
    popup_open: bool,
    /// All worktrees of the open repo, main first (from the last refresh snapshot).
    /// Length ≤ 1 ⇔ no linked worktrees ⇔ the chip is hidden.
    list: Vec<git::Worktree>,
    /// Changed-file count per worktree path, filled asynchronously on popup open
    /// (missing entry = still loading). Keyed by the worktree's root path.
    counts: std::collections::HashMap<PathBuf, usize>,
    /// Bumped on each popup open so a stale background count-gather can't overwrite
    /// a newer one.
    counts_gen: u64,
    /// Keyboard highlight (index into `list`).
    hl: Option<usize>,
    /// The open popup's focus — it takes the keyboard (↑↓ ⏎ ⎋).
    focus: FocusHandle,
}

impl WorktreePopup {
    fn new(cx: &mut App) -> Self {
        Self {
            popup_open: false,
            list: Vec::new(),
            counts: std::collections::HashMap::new(),
            counts_gen: 0,
            hl: None,
            focus: cx.focus_handle(),
        }
    }
}

/// The in-editor find/replace bar's state, grouped out of the `Kyde` god-struct. Targets
/// whichever editor was focused when it opened (`target`). Built via [`FindBar::new`], which
/// wires the query box's live re-search subscription.
struct FindBar {
    /// Whether the find bar is open.
    open: bool,
    /// Whether the replace row is shown.
    replace: bool,
    /// The editor being searched — the focused one when the bar opened (file editor, any
    /// diff/merge/compare/local-history pane). `None` until first opened.
    target: Option<Entity<CodeEditor>>,
    /// The window the bar (and `target`) lives in.
    host: FindHost,
    /// `target`'s `content_gen` at the last scan, so a burst of change events for text
    /// already scanned (Replace All emits one per replacement) re-scans nothing.
    scanned_gen: u64,
    /// Re-scans when `target`'s text changes (a file switch, an edit, a reload).
    target_sub: Option<gpui::Subscription>,
    /// Search box.
    query: Entity<CodeEditor>,
    /// Replace box.
    replace_query: Entity<CodeEditor>,
    /// Byte ranges of the current matches in the target editor.
    matches: Vec<std::ops::Range<usize>>,
    /// Index of the active match within `matches`.
    idx: usize,
}

impl FindBar {
    /// Build the find/replace bar (both single-line inputs use the `FindBar` key context for
    /// their enter/escape bindings) and wire the query box's live re-search subscription.
    fn new(cx: &mut Context<Kyde>) -> Self {
        let query = cx.new(|cx| {
            let mut e = CodeEditor::single_line(cx, "Find");
            e.ctx_override = Some("FindBar");
            e
        });
        let replace_query = cx.new(|cx| {
            let mut e = CodeEditor::single_line(cx, "Replace");
            e.ctx_override = Some("FindBar");
            e
        });
        cx.subscribe(&query, |this, _e, ev, cx| {
            if matches!(ev, EditorEvent::Changed) && this.find.open {
                this.recompute_find(cx);
            }
        })
        .detach();
        Self {
            open: false,
            replace: false,
            target: None,
            host: FindHost::Main,
            scanned_gen: 0,
            target_sub: None,
            query,
            replace_query,
            matches: Vec::new(),
            idx: 0,
        }
    }
}

/// The Go-to-File / Find-in-Files / Actions overlay's state (one overlay, several modes),
/// grouped out of the `Kyde` god-struct. Built via [`Finder::new`], which wires the query
/// box's change subscription (in-memory fuzzy match inline, `git grep` content search
/// debounced on a background thread).
struct Finder {
    /// Whether the overlay is open.
    open: bool,
    /// Files (Go to File) vs Content (Find in Files) vs Actions palette — same overlay.
    mode: FinderMode,
    /// Search box.
    query: Entity<CodeEditor>,
    /// Fuzzy file-path results (Files mode).
    results: Vec<PathBuf>,
    /// Content-search hits (Content mode).
    content_results: Vec<ContentHit>,
    /// Matching palette-action indices (Actions mode).
    action_results: Vec<usize>,
    /// Highlighted result row.
    selected: usize,
    /// Bumped on every Find-in-Files keystroke; the debounced background `git grep` only
    /// applies its results when its captured generation still matches (drops stale searches).
    search_gen: u64,
    /// macOS: the overlay's own window is open (or opening) — see `views::finder`.
    #[cfg(target_os = "macos")]
    own_window: bool,
}

impl Finder {
    /// Build the finder overlay + wire the query box's change subscription: Content mode
    /// debounces a background `git grep`, every other mode is an inline fuzzy match.
    fn new(cx: &mut Context<Kyde>) -> Self {
        let query = cx.new(|cx| CodeEditor::single_line(cx, "Type to search files…"));
        cx.subscribe(&query, |this, _e, ev, cx| {
            if matches!(ev, EditorEvent::Changed) && this.finder.open {
                if this.finder.mode == FinderMode::Content {
                    this.schedule_content_search(cx);
                } else {
                    this.recompute_finder(cx);
                    cx.notify();
                }
            }
        })
        .detach();
        Self {
            open: false,
            mode: FinderMode::Files,
            query,
            results: Vec::new(),
            content_results: Vec::new(),
            action_results: Vec::new(),
            selected: 0,
            search_gen: 0,
            #[cfg(target_os = "macos")]
            own_window: false,
        }
    }
}

/// The first-run / reopened keymap-picker overlay's state, grouped out of the `Kyde`
/// god-struct (see `render_onboarding`).
struct Onboarding {
    /// Whether the picker overlay is open.
    open: bool,
    /// True until the user has picked a keymap — the picker can't be dismissed while set.
    forced: bool,
    /// The preset currently highlighted in the picker (confirmed via Continue).
    choice: Preset,
    /// Pending state of the "Install shell command" checkbox in the picker;
    /// applied (symlink created) when the user confirms with Continue.
    install_cmd: bool,
    /// Last shell-command install error, shown under the checkbox.
    shell_cmd_error: Option<String>,
}

/// The bottom terminal panel's state, grouped out of the `Kyde` god-struct. The control
/// state (`panel`) is always compiled — it's the pure, unit-tested open/close/toggle/focus
/// state machine (see `src/term_panel.rs`) — so always-compiled code (e.g. `switch_mode`'s
/// un-maximize) can touch it without a `cfg` gate. Only the PTY-backed tab views + the
/// panel height live behind the `terminal` feature, centralising the gates here instead of
/// scattering them across the `Kyde` struct + constructor.
struct TermState {
    /// Control state of the panel — open / active / maximized / focus-pending.
    panel: TermPanel,
    /// One PTY-backed `TerminalView` entity per tab, left→right in open order.
    #[cfg(feature = "terminal")]
    tabs: Vec<Entity<terminal::TerminalView>>,
    /// Height (px) of the terminal panel, drag-resizable via its top divider.
    #[cfg(feature = "terminal")]
    height: f32,
}

impl TermState {
    fn new() -> Self {
        Self {
            // Starts closed; the persisted "maximized" preference is restored when it opens
            // (act_toggle_terminal), so the default (all-false) is correct here.
            panel: TermPanel::default(),
            #[cfg(feature = "terminal")]
            tabs: Vec::new(),
            #[cfg(feature = "terminal")]
            height: 260.0,
        }
    }
}

/// Linux's own-look choices in Settings → Appearance, grouped out of the `Kyde` god-struct.
/// They're kept in `ui.json`, next to the other display prefs, and read again at start.
#[cfg(target_os = "linux")]
struct DesktopLook {
    /// Theme → Match desktop: draw with the desktop's fonts and colours (a `theme::Overlay`).
    match_desktop: bool,
    /// Terminal → Your terminal: the terminal and agent tabs draw with the user's own terminal
    /// app's colours and font (a `theme::TerminalLook`); off is Kyde's own terminal.
    own_terminal: bool,
    /// The terminal app Your terminal last read (its name, for the note under the choice).
    terminal_app: Option<&'static str>,
    /// Text → Your desktop's: glyphs drawn as the desktop draws text (antialiasing, hinting);
    /// off is Kyde's own smooth text. Takes effect at start (`platform::desktop::text`).
    desktop_text: bool,
    /// What the desktop's text rendering read as when Your desktop's was picked in Settings,
    /// for the note under the choice until a restart applies it.
    text_read: Option<platform::desktop::text::DesktopText>,
}

#[cfg(target_os = "linux")]
impl DesktopLook {
    /// The saved choices. A `ui.json` from before the Terminal or Text choice existed gives Your
    /// terminal and Your desktop's text exactly when Match desktop is on, as turning Match
    /// desktop on now does.
    fn load() -> Self {
        let match_desktop = load_ui_bool("match_desktop", false);
        Self {
            match_desktop,
            own_terminal: load_ui_bool("own_terminal_look", match_desktop),
            terminal_app: None,
            desktop_text: load_ui_bool("desktop_text", match_desktop),
            text_read: None,
        }
    }
}

/// The Agents view's state (spaces → worktrees → tabs; see `agents.rs` for the pure model and
/// `views/agents.rs` for the UI). The persisted layout is `cfg`; the PTY-backed tabs are
/// runtime-only and live behind the `terminal` feature. Global, NOT per project — switching
/// the open project keeps every agent running.
struct AgentsView {
    /// Spaces + their worktrees, start commands, cleanup policy (`agents.json`).
    cfg: kyde_config::agents::AgentsCfg,
    /// The worktree on screen: a space's own folder or one of its linked worktrees. It is also
    /// the active worktree: Explorer / Commit / History show its code.
    selected: Option<PathBuf>,
    /// Checked-out branch per worktree, gathered off the UI thread on entering the view.
    branches: std::collections::HashMap<PathBuf, String>,
    /// Spaces inside a git repo (new worktrees are offered only for these).
    git_spaces: std::collections::HashSet<PathBuf>,
    /// Changed-files / unpushed counts per worktree, refreshed with `branches`.
    git: std::collections::HashMap<PathBuf, agents::WtGit>,
    /// A git refresh is in flight (the periodic one skips rather than piling up).
    git_refreshing: bool,
    /// The sidebar's list: Code (spaces) / Issues / Pull Requests / CI.
    side_tab: SideTab,
    /// Where each project's open PRs stand for you (`pr_activity`) — what the bulk button
    /// decides on, whatever the list is filtered to.
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    pr_activity: std::collections::HashMap<PathBuf, Vec<kyde_git::github::PrActivity>>,
    /// When each project's was last asked for (it's throttled).
    #[cfg(feature = "terminal")]
    pr_activity_at: std::collections::HashMap<PathBuf, std::time::Instant>,
    /// When each project's last read came back, and why it failed if it did — what the
    /// Something new screen says of a watched project.
    #[cfg(feature = "terminal")]
    pr_read: std::collections::HashMap<PathBuf, (std::time::Instant, Option<String>)>,
    /// The PRs (`pr_key`) already looked at for what was handed over before Kyde kept a
    /// record of it (`agents_recover_acted`) — once a run each.
    #[cfg(feature = "terminal")]
    pr_recovered: std::collections::HashSet<String>,
    /// Assigned issues / open PRs per project.
    issues: std::collections::HashMap<PathBuf, GhList<kyde_git::github::Issue>>,
    /// Whose issues / which PRs those tabs list, and the search narrowing both.
    issue_filter: kyde_git::github::IssueFilter,
    pr_filter: kyde_git::github::PrFilter,
    gh_query: Entity<CodeEditor>,
    /// Debounce generation for re-searching as you type.
    gh_query_gen: u64,
    /// When each GitHub tab's lists were last (re)fetched — they go stale as PRs merge.
    gh_fetched: std::collections::HashMap<SideTab, std::time::Instant>,
    /// The one project the Issues / Pull Requests / CI tabs are narrowed to — set by a
    /// project row's jump buttons, cleared by its chip or going back to Code.
    gh_scope: Option<PathBuf>,
    /// The Issues / Pull Requests filter dropdown.
    gh_filter_sel: ui::SelectState,
    /// The issue / PR the main panel shows on those tabs: (project, tab, number).
    gh_selected: Option<(PathBuf, SideTab, u64)>,
    /// Its full text — `None` while loading, `Err` = gh's reason.
    gh_detail: Option<Result<kyde_git::github::ItemDetail, String>>,
    /// Its body, rendered as markdown.
    gh_body: Entity<mdview::MarkdownView>,
    /// Which part of a PR the detail shows.
    gh_pr_tab: PrTab,
    /// The selected issue / PR's conversation, ready to render.
    gh_cards: Vec<GhCard>,
    /// Its unresolved review threads, ready to hand to an agent (Action comments).
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    gh_unresolved: Vec<agents::Feedback>,
    /// On your own PR, what was said to you in its conversation since your last word
    /// (`pr_talk`), which Action comments hands over with the threads; `None` until read
    /// (or when it couldn't be).
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    gh_talk: Option<Vec<(String, String, String)>>,
    /// Review feedback queued per PR worktree until its agent can take it.
    #[cfg(feature = "terminal")]
    feedback: std::collections::HashMap<PathBuf, PrFeedback>,
    /// The comment box under it (scrolled by `gh_comment_scroll` once it outgrows the box),
    /// and the inline-thread reply box (with the thread it's for).
    gh_comment: Entity<CodeEditor>,
    gh_comment_scroll: ScrollHandle,
    gh_reply: Entity<CodeEditor>,
    gh_reply_to: Option<u64>,
    /// A comment / reply / close / approve / merge is being sent.
    gh_posting: bool,
    /// Each project's merge settings (allowed methods, your default, your access), fetched
    /// with the first PR shown from it.
    gh_merge: std::collections::HashMap<PathBuf, kyde_git::github::RepoMerge>,
    /// The merge method picked in the merge box (`None` = the repo's default for you), its
    /// dropdown, and whether Merge was clicked once and now asks to confirm.
    merge_method: Option<kyde_git::github::MergeMethod>,
    gh_merge_sel: ui::SelectState,
    merge_armed: bool,
    /// Kyde's window is frontmost (alerts fire for on-screen tabs too when it isn't).
    window_active: bool,
    /// When the last alert sound played — a burst of agents finishing plays one.
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    last_sound: Option<std::time::Instant>,

    /// A read of the agents' hook state files is in flight.
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    hooks_polling: bool,
    /// The background agent whose work is on screen (by id), picked in its worktree's strip
    /// over that worktree's own tabs; `None` = the tab (or, with none, its first one).
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    sub_shown: Option<String>,
    /// Its work's scroll — kept at the newest step while you're there.
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    sub_scroll: ScrollHandle,
    /// Background agents that stopped: their work stays in the worktree each worked in until
    /// you dismiss it (saved, so a relaunch keeps it too — `agents::done_path`).
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    done_subs: Vec<agents::DoneSub>,
    /// The Claude Code hook was installed / removed per the setting this launch.
    hooks_synced: bool,
    /// The space / worktree / tab being renamed in place, and the name field.
    renaming: Option<RenameTarget>,
    rename_input: Entity<CodeEditor>,
    /// The sidebar is hidden (just the agent on screen).
    sidebar_hidden: bool,
    /// Launch reattached the agent hosts still running (autostart waits for that).
    hosts_restored: bool,
    /// A scan for agent hosts to adopt is in flight.
    #[cfg_attr(not(all(feature = "terminal", unix)), allow(dead_code))]
    hosts_scanning: bool,
    /// Hosts whose tab was closed (killed) — not to be adopted again while they wind down.
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    closed_hosts: std::collections::HashSet<String>,
    /// The scrollback window's editor.
    scrollback: Entity<CodeEditor>,
    /// The sidebar row under the mouse: only it shows its action / remove button (which then
    /// takes room, pushing the git badges left).
    hovered_row: Option<SharedString>,
    /// That PR's diff, row by row — `None` while loading, `Err` = gh's reason.
    gh_diff: Option<Result<std::sync::Arc<Vec<kyde_git::github::DiffRow>>, String>>,
    prs: std::collections::HashMap<PathBuf, GhList<kyde_git::github::PullRequest>>,
    /// What each worktree's agent session is about (Claude Code's own title + prompts).
    contexts: std::collections::HashMap<PathBuf, agents::AgentContext>,
    /// The context panel beside the terminal is open.
    context_open: bool,
    /// The worktree the "Remove worktree?" window is asking about: (space, worktree).
    removing: Option<(PathBuf, PathBuf)>,
    /// The tabs (by id) the "Close tab?" window is asking about.
    #[cfg(feature = "terminal")]
    closing: Vec<String>,
    /// Worktrees being removed in the background — hidden from the sidebar meanwhile.
    hiding: std::collections::HashSet<PathBuf>,
    /// Worktrees whose tabs were opened this launch (their saved tabs are now the live ones).
    #[cfg(feature = "terminal")]
    restored: std::collections::HashSet<PathBuf>,
    /// Worktrees whose last tab you closed this launch: opening one shows its empty pane, not
    /// its last session resumed, until a tab is started there.
    #[cfg(feature = "terminal")]
    closed: std::collections::HashSet<PathBuf>,
    /// Each space's own checkout vs its remote mainline, from the last background sync.
    main_sync: std::collections::HashMap<PathBuf, agents::MainSync>,
    /// Per space: when its merged PRs were last asked for, and each one's head branch → the
    /// commit it was merged at (`agents_refresh_merged`).
    merged: std::collections::HashMap<
        PathBuf,
        (
            std::time::Instant,
            std::collections::HashMap<String, String>,
        ),
    >,
    /// Per space, read with `merged`: each open pull request by its head branch — what a
    /// worktree's row and Clean Up line name while its work is still up for review.
    open_prs: std::collections::HashMap<
        PathBuf,
        std::collections::HashMap<String, kyde_git::github::PullRequest>,
    >,
    /// A cleanup pass is gathering facts in the background.
    #[cfg(feature = "terminal")]
    sweeping: bool,
    /// The Clean Up window's ticked worktrees.
    #[cfg(feature = "terminal")]
    cleanup_checked: std::collections::HashSet<PathBuf>,
    /// The Clean Up window's ticked finished tabs, as (worktree, spawn time).
    #[cfg(feature = "terminal")]
    cleanup_tabs: std::collections::HashSet<(PathBuf, std::time::SystemTime)>,
    /// The Clean Up window's ticked stopped background agents, by id.
    #[cfg(feature = "terminal")]
    cleanup_subs: std::collections::HashSet<String>,
    /// The Clean Up window's approved pull requests.
    #[cfg(feature = "terminal")]
    approved: ApprovedList,
    /// The Pull Requests screen is up, in place of the main pane (its Done goes back).
    #[cfg(feature = "terminal")]
    prs_screen: bool,
    /// The Pull Requests screen's list of what's new, as it stood when the screen opened.
    #[cfg(feature = "terminal")]
    bulk: BulkTargets,
    /// Its rows unticked: (Action comments rather than Review, project, PR number).
    #[cfg(feature = "terminal")]
    bulk_skip: std::collections::HashSet<(bool, PathBuf, u64)>,
    /// Its projects folded shut.
    #[cfg(feature = "terminal")]
    bulk_folded: std::collections::HashSet<PathBuf>,
    /// The projects whose PRs the bulk button asked GitHub about again, not back yet: the
    /// window says it's checking, and takes the fresh list as each lands.
    #[cfg(feature = "terminal")]
    bulk_checking: std::collections::HashSet<PathBuf>,
    /// A main sync is in flight / when the last one finished (throttle).
    main_syncing: bool,
    main_synced_at: Option<std::time::Instant>,
    /// Width (px) of the spaces sidebar, drag-resizable.
    sidebar_w: f32,
    /// Live tabs per worktree path.
    #[cfg(feature = "terminal")]
    tabs: std::collections::HashMap<PathBuf, AgentTabs>,
    /// A find across agent tabs: its matches per tab, as last counted.
    #[cfg(feature = "terminal")]
    find: AgentFind,
    /// Worktrees being checked out — each a pending row, and a setup screen when selected.
    creating: Vec<Creating>,
    /// Review worktrees being brought up to their PR's latest commits, until the re-review's
    /// tab starts — on it meanwhile, so no second re-review starts beside it.
    rereviewing: std::collections::HashSet<PathBuf>,
    /// A project / worktree row being dragged to a new place in the sidebar.
    drag: Option<SideDrag>,
    /// A tab (by id) being dragged to a new place in its worktree's strip.
    #[cfg(feature = "terminal")]
    tab_drag: ui::reorder::Reorder<String>,
    /// The issue / review / re-review prompt templates (Settings → Agents).
    issue_prompt_input: Entity<CodeEditor>,
    review_prompt_input: Entity<CodeEditor>,
    rereview_prompt_input: Entity<CodeEditor>,
    /// One-line status under the sidebar (cleanup result, git error, …).
    note: Option<String>,
    /// The start command input (Settings → Agents, and the first-run setup overlay).
    default_cmd_input: Entity<CodeEditor>,
    /// The setup overlay has taken keyboard focus (once per showing).
    setup_focused: bool,
    /// Debounce generation for persisting `cfg` while typing.
    save_gen: u64,
    /// The 1 s status/cleanup ticker is running (stops itself once no tabs remain).
    #[cfg(feature = "terminal")]
    ticking: bool,
    /// Focus the visible agent tab on the next paint (set where no `Window` is at hand).
    focus_pending: bool,
    /// This launch already auto-started the selected worktree's agent (once — closing its
    /// tabs later must not respawn them on every visit).
    autostarted: bool,
    /// `contexts` has been read at least once — so auto-start knows each worktree's latest
    /// Claude session and can resume it.
    contexts_loaded: bool,
    /// The CI tab: each project's GitHub Actions runs and the selected one's jobs + log.
    ci: CiView,
    /// Kyde's own Claude calls this week, for the sidebar's monitor and its window.
    own_use: OwnUse,
}

/// Kyde's own Claude calls this week — the `claude -p` runs it makes with no prompt of yours
/// behind them — as the sidebar's monitor and its window show them (`views/agents/own_use.rs`).
#[derive(Default)]
struct OwnUse {
    /// The week's calls, summed up from their record.
    summary: kyde_config::claude_usage::Summary,
    /// Everything Claude Code spent on this Mac this week, at list prices: `None` until read —
    /// it's read only while Kyde's own calls cost something this week.
    all_usd: Option<f64>,
    /// The transcript reader, kept so each read takes only what's new; out while one runs.
    spend: Option<kyde_config::claude_usage::Spend>,
    /// A read is under way.
    reading: bool,
    /// Read at least once.
    loaded: bool,
}

/// The Agents sidebar's CI tab (see `views/agents/ci.rs`). The selected run is the shared
/// `gh_selected` (its id in the number slot).
struct CiView {
    /// The latest workflow runs per project.
    runs: std::collections::HashMap<PathBuf, GhList<kyde_git::github::WorkflowRun>>,
    /// Which runs the list shows (`None` = all) — filtered as it renders, no re-fetch.
    filter: Option<kyde_git::github::RunState>,
    /// The selected run's jobs — `None` while loading, `Err` = gh's reason.
    detail: Option<Result<kyde_git::github::RunDetail, String>>,
    /// Its failed steps' output, row by row — `None` while loading, `Err` = gh's reason.
    log: Option<Result<std::sync::Arc<Vec<kyde_git::github::LogRow>>, String>>,
    log_scroll: gpui::UniformListScrollHandle,
    /// Runs whose re-run is being asked for.
    rerunning: std::collections::HashSet<u64>,
}

impl CiView {
    fn new() -> Self {
        Self {
            runs: std::collections::HashMap::new(),
            filter: None,
            detail: None,
            log: None,
            log_scroll: gpui::UniformListScrollHandle::new(),
            rerunning: std::collections::HashSet::new(),
        }
    }
}

/// Which list the Agents sidebar shows.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum SideTab {
    /// Spaces → worktrees (the agents).
    Code,
    /// GitHub issues assigned to you, for the chosen project.
    Issues,
    /// Open pull requests, for the chosen project.
    Prs,
    /// GitHub Actions runs, for the chosen project.
    Ci,
}

/// A GitHub list for one project, fetched with `gh` in the background.
enum GhList<T> {
    Loading,
    Ready(Vec<T>),
    /// `gh`'s reason (not logged in, issues disabled, not a GitHub repo…).
    Failed(String),
}

/// What a new worktree is checked out from.
#[derive(Clone)]
enum WtSource {
    /// A new branch (named so) off the freshly fetched remote mainline.
    NewBranch(String),
    /// Pull request #n's branch (`gh pr checkout`).
    Pr(u64),
    /// A detached HEAD at the freshly fetched remote mainline, for a cloud session to be
    /// continued in (`claude --teleport` checks out the session's own branch there — a branch
    /// of our own would just be left behind).
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    Teleport,
}

/// What's being dragged in the sidebar.
#[derive(Clone, PartialEq, Eq, Debug)]
enum DragItem {
    Space(PathBuf),
    /// A group of projects, by id.
    Group(u32),
    /// A linked worktree (a project's own checkout stays first).
    Worktree {
        space: PathBuf,
        wt: PathBuf,
    },
}

/// A sidebar drag: pressed on a row, active once the mouse has moved, over a drop target
/// (a project — or a group's header, meaning into it — for a project; a group for a group; a
/// worktree, or the project's own checkout, for a worktree).
struct SideDrag {
    item: DragItem,
    from: gpui::Point<gpui::Pixels>,
    active: bool,
    over: Option<DropOver>,
}

/// What a sidebar drag is over.
#[derive(Clone, PartialEq, Eq, Debug)]
enum DropOver {
    /// A project's header or one of its worktree rows (that project / that worktree).
    Path(PathBuf),
    /// A group's header (or its empty-group hint).
    Group(u32),
}

/// Where the drop line goes.
#[derive(Clone, PartialEq, Eq, Debug)]
enum DropLine {
    BeforeSpace(PathBuf),
    AfterSpace(PathBuf),
    BeforeGroup(u32),
    AfterGroup(u32),
    /// A project dropped on a group's header goes into it (the header lights up).
    IntoGroup(u32),
    BeforeRow(PathBuf),
    AfterRow(PathBuf),
}

/// A worktree being checked out.
struct Creating {
    space: PathBuf,
    /// Its folder name (the pending row's label).
    name: String,
    path: PathBuf,
    /// What the setup screen says ("Setting up a review of #12").
    doing: String,
}

/// What a new worktree is for: its agent's first prompt and tab name, its title until the
/// agent titles it, and what the setup screen says meanwhile.
#[derive(Clone)]
struct WtStart {
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    prompt: String,
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    tab: String,
    origin: String,
    doing: String,
    /// Take you to it while it's set up (else it's set up out of sight: Kyde following up
    /// on a pull request by itself).
    focus: bool,
    /// A review's pull request and the head commit it's handed: noted as reviewed once its
    /// agent starts, not before — a setup that never finishes (Kyde quit meanwhile) has
    /// handed nothing over, so the PR is offered again.
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    review: Option<(u64, String)>,
}

/// What's being renamed in the Agents sidebar / tab strip.
#[derive(Clone, PartialEq, Eq, Debug)]
enum RenameTarget {
    Space(PathBuf),
    /// A group of projects, by id.
    Group(u32),
    Worktree(PathBuf),
    /// A worktree's tab, by its id.
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    Tab(PathBuf, String),
}

/// Which part of a pull request its detail shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PrTab {
    Conversation,
    Commits,
    Checks,
    Files,
}

/// One entry of an issue / PR conversation, ready to render.
enum GhCard {
    /// The description or a comment.
    Comment {
        author: String,
        at: String,
        verb: &'static str,
        body: Entity<mdview::MarkdownView>,
        /// Its markdown, to hand to an agent (`None`: the description or a bot's comment — a
        /// deploy link, a CI report — which isn't feedback).
        #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
        raw: Option<String>,
    },
    /// A submitted review, its summary and its inline threads.
    Review {
        author: String,
        at: String,
        state: String,
        body: Option<Entity<mdview::MarkdownView>>,
        /// The summary's markdown, to hand to an agent.
        #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
        raw: String,
        threads: Vec<GhThread>,
    },
    /// A pushed commit.
    Commit {
        oid: String,
        headline: String,
        author: String,
        at: String,
    },
}

/// An inline review thread: the file, the last diff lines it's on, its comments.
struct GhThread {
    /// Its first comment's id — replies go to it.
    root: u64,
    path: String,
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    line: Option<u64>,
    /// Marked resolved on GitHub (`None`: unknown).
    resolved: Option<bool>,
    hunk: Vec<kyde_git::github::DiffRow>,
    /// `(author, at, rendered body, its markdown)`.
    comments: Vec<(String, String, Entity<mdview::MarkdownView>, String)>,
}

/// One pull request for the bulk button, with its project.
#[cfg(feature = "terminal")]
type PrJob = (PathBuf, kyde_git::github::PrActivity);

/// The pull requests the Agents header's bulk button acts on (`agents_bulk_targets`).
#[cfg(feature = "terminal")]
#[derive(Default, Clone)]
struct BulkTargets {
    /// Other people's, your review asked for, with code no agent has reviewed yet.
    review: Vec<PrJob>,
    /// Your own, with review comments newer than the ones last actioned.
    comments: Vec<PrJob>,
}

/// The Clean Up window's approved pull requests of yours, and merging them
/// (`views/agents/approved.rs`).
#[cfg(feature = "terminal")]
#[derive(Default)]
struct ApprovedList {
    rows: Vec<ApprovedRow>,
    /// GitHub is being asked for them.
    checking: bool,
    /// Projects GitHub couldn't be asked about, and why.
    failed: Vec<(PathBuf, String)>,
}

/// One approved pull request in the Clean Up window, with its project.
#[cfg(feature = "terminal")]
struct ApprovedRow {
    space: PathBuf,
    pr: kyde_git::github::ApprovedPr,
    /// Ticked or unticked by you; `None` follows whether anything's in the way, which the
    /// worktrees' git state, read after the list lands, can still change.
    ticked: Option<bool>,
    merge: MergeStep,
}

/// Where merging an [`ApprovedRow`] stands.
#[cfg(feature = "terminal")]
#[derive(Debug, Clone, PartialEq, Eq)]
enum MergeStep {
    /// Not asked for yet.
    Offered,
    /// Asked for, after the ones before it in its project.
    Queued,
    /// GitHub is merging it.
    Merging,
    Merged,
    /// GitHub wouldn't: its reason.
    Refused(String),
}

/// Review feedback on a PR waiting for the agent in its worktree, and where handing it over
/// stands.
#[cfg(feature = "terminal")]
struct PrFeedback {
    space: PathBuf,
    pr: kyde_git::github::PullRequest,
    /// Not handed over yet, oldest first.
    items: Vec<agents::Feedback>,
    /// A fresh agent is being set up for them (its worktree made, or brought up to the PR's
    /// latest commits): it starts on every item queued by then.
    preparing: bool,
    /// A check that its agent still runs is in flight.
    checking: bool,
}

/// A find across agent tabs (this worktree's or every worktree's — `terminal::FindScope`):
/// how many matches each tab held for `query` when last counted.
#[cfg(feature = "terminal")]
#[derive(Default)]
struct AgentFind {
    /// Bumped per count asked for; a count lands only if no newer one was.
    gen: u64,
    query: terminal::FindQuery,
    /// Matches per tab id.
    counts: std::collections::HashMap<String, usize>,
}

/// One worktree's live tabs, left→right, and which one is shown.
#[cfg(feature = "terminal")]
struct AgentTabs {
    tabs: Vec<AgentTab>,
    active: usize,
}

/// One live agent tab: the PTY terminal plus the clock behind its status dot + cleanup.
#[cfg(feature = "terminal")]
struct AgentTab {
    view: Entity<terminal::TerminalView>,
    /// Its id — names its state file (written by the Claude Code hook) and agent host.
    id: String,
    /// A name you gave it.
    name: Option<String>,
    /// What its Claude Code hook last reported, and when (from the state file).
    hook: Option<(agents::Hook, std::time::Instant)>,
    /// The state file's mtime when last read — it's re-read only when it changes.
    hook_seen: Option<std::time::SystemTime>,
    /// The write file's mtime when last read, and the last file its agent wrote in this
    /// repository — where it's at work (`agents::repo_write`).
    wrote: Option<(std::time::SystemTime, Option<agents::WriteReport>)>,
    /// Background agents (Claude Code subagents) its session started that are still at work —
    /// shown in the worktree each works in — and their folder's mtime when last read.
    subs: Vec<agents::SubAgent>,
    subs_seen: Option<std::time::SystemTime>,
    /// The helpers it has followed into their worktree (each once — `agents::helper_to_follow`).
    followed: std::collections::HashSet<String>,
    /// It's in a worktree a helper took it to while its session was in this one: it stays
    /// there until its session moves or writes something itself.
    held: Option<PathBuf>,
    /// Last output, for the working dot.
    last_output: Option<std::time::Instant>,
    /// Last output OR last time on screen — what the cleanup's idle rule measures, and how
    /// long ago you left a tab Auto mode would close.
    last_active: std::time::Instant,
    /// Produced output while off screen (the "done, look at me" dot).
    unseen: bool,
    /// Started with the space's start command (vs a plain shell tab).
    agent: bool,
    /// The dot as last painted — repaint only when the state actually changes.
    shown: agents::AgentState,
    /// A prompt has been submitted here (the first one triggers a quick title read). Output
    /// before that (a banner, a resume's replay) isn't "unseen".
    prompted: bool,
    /// When a prompt was last sent to it in its pane — typed, or a quick action — rather than
    /// the task it started with (that one comes on its command line): you're talking to it.
    talked: Option<std::time::Instant>,
    /// It holds real work — started on a task, resumed, or prompted — so the "never used"
    /// cleanup rule leaves it alone.
    used: bool,
    /// Its current turn is one Claude Code woke it for (`agents::HookReport::woken`), not
    /// one you gave it — finishing it plays no alert.
    woken: bool,
    /// When it started — matched against new Claude Code session files to learn `session`.
    spawned_at: std::time::SystemTime,
    /// Its Claude Code session id, once known (saved, so a relaunch can `--resume` it).
    session: Option<String>,
    /// Its session's file, as its hook last named it — where its model is read from.
    transcript: Option<PathBuf>,
    /// The model its Claude Code is on, as Claude Code names it ("Opus 5.5"), once known —
    /// shown, and switched, from the pane's bottom-right corner.
    model: Option<String>,
    /// The follow-ups it offers beside its model (`agents::QuickAction`), picked for the turn
    /// that ended at `actions_for` (its `Done` report's time) — shown only while that's still
    /// its latest report.
    actions: Vec<agents::QuickAction>,
    actions_for: Option<std::time::Instant>,
    /// It continues a claude.ai/code cloud session (`agents_teleport_tab`): marked so.
    teleported: bool,
    /// Its teleported session hasn't been handed `/remote-control` yet: a teleport starts
    /// without Remote Control, so the conversation would drop out of the Claude app
    /// (`agents_remote_control`).
    rc_pending: bool,
    /// The cleanup's finding: why this tab can be closed (`None` = keep it).
    verdict: Option<String>,
    /// The last AI "is it done?" check: the output it had seen, and its answer.
    ai: Option<AiCheck>,
}

#[cfg(feature = "terminal")]
impl AgentTab {
    /// How long since it last printed anything (since it was last active, for one that never
    /// has) — the quiet spell the cleanup waits out before judging it. Unlike `last_active`,
    /// looking at the tab doesn't restart it.
    fn quiet_for(&self, now: std::time::Instant) -> std::time::Duration {
        now.saturating_duration_since(self.last_output.unwrap_or(self.last_active))
    }
}

/// One tab's hook files, read off the UI thread where they changed (`agents_poll_hooks`).
#[cfg(feature = "terminal")]
struct HookRead {
    /// The tab's worktree and id.
    wt: PathBuf,
    id: String,
    /// Its state file, when that changed: its mtime and what it says.
    state: Option<(std::time::SystemTime, Option<agents::HookReport>)>,
    /// The other worktree its agent is at work in, if it is.
    moved: Option<PathBuf>,
    /// Its write file, when that changed: its mtime and the last write in the repository.
    wrote: Option<(std::time::SystemTime, Option<agents::WriteReport>)>,
    /// Its background agents, when they or its state changed — with their folder's mtime.
    subs: Option<(Option<std::time::SystemTime>, agents::SubsRead)>,
    /// The worktree its session is in (`agents::session_worktree`).
    session: Option<PathBuf>,
    /// A helper of its to follow into the worktree it works in (`agents::helper_to_follow`).
    follow: Option<(String, PathBuf)>,
    /// The model its session is on, read when it reported ready or done.
    model: Option<String>,
}

/// One AI "is this tab done?" answer, and what it was asked about.
#[cfg(feature = "terminal")]
struct AiCheck {
    /// The tab's last output when asked — it's asked again only after new output.
    after: Option<std::time::Instant>,
    /// `Some(why)` = done.
    done: Option<String>,
}

impl AgentsView {
    fn new(cx: &mut Context<Kyde>) -> Self {
        let cfg = kyde_config::agents::AgentsCfg::load();
        agents::set_own_calls(cfg.own_calls);
        let default_cmd_input = cx.new(|cx| {
            let mut e = CodeEditor::single_line(cx, kyde_config::agents::DEFAULT_COMMAND);
            e.set_content(cfg.command.clone(), Lang::PlainText, cx);
            e
        });
        // The Issues / Pull Requests search: re-query GitHub once typing pauses.
        let gh_query =
            cx.new(|cx| CodeEditor::single_line(cx, "Search — words, label:bug, assignee:name…"));
        cx.subscribe(&gh_query, |this, _e, ev, cx| {
            if matches!(ev, EditorEvent::Changed) {
                this.agents_query_changed(cx);
            }
        })
        .detach();
        // The prompt templates: an editor each, saved as you type (blank = the standard one).
        let prompt_editor = |text: &str, standard: &str, cx: &mut Context<Kyde>| {
            cx.new(|cx| {
                let mut e = CodeEditor::new(cx, String::new(), Lang::PlainText, standard);
                e.soft_wrap = true;
                e.fill_height = true;
                e.set_content(
                    if text.trim().is_empty() {
                        standard
                    } else {
                        text
                    }
                    .to_string(),
                    Lang::PlainText,
                    cx,
                );
                e
            })
        };
        let gh_comment_scroll = ScrollHandle::new();
        let issue_prompt_input =
            prompt_editor(&cfg.issue_prompt, kyde_config::agents::ISSUE_PROMPT, cx);
        let review_prompt_input =
            prompt_editor(&cfg.review_prompt, kyde_config::agents::REVIEW_PROMPT, cx);
        let rereview_prompt_input = prompt_editor(
            &cfg.rereview_prompt,
            kyde_config::agents::REREVIEW_PROMPT,
            cx,
        );
        let save_prompt = |which: fn(&mut kyde_config::agents::AgentsCfg) -> &mut String,
                           standard: &'static str| {
            move |this: &mut Kyde,
                  e: Entity<CodeEditor>,
                  ev: &EditorEvent,
                  cx: &mut Context<Kyde>| {
                if !matches!(ev, EditorEvent::Changed) {
                    return;
                }
                let text = e.read(cx).text().trim().to_string();
                // The standard text unchanged is stored as "use the standard" (it may improve).
                let text = if text == standard {
                    String::new()
                } else {
                    text
                };
                let slot = which(&mut this.agents.cfg);
                if *slot != text {
                    *slot = text;
                    this.agents_save(cx);
                }
            }
        };
        cx.subscribe(
            &issue_prompt_input,
            save_prompt(|c| &mut c.issue_prompt, kyde_config::agents::ISSUE_PROMPT),
        )
        .detach();
        cx.subscribe(
            &review_prompt_input,
            save_prompt(|c| &mut c.review_prompt, kyde_config::agents::REVIEW_PROMPT),
        )
        .detach();
        cx.subscribe(
            &rereview_prompt_input,
            save_prompt(
                |c| &mut c.rereview_prompt,
                kyde_config::agents::REREVIEW_PROMPT,
            ),
        )
        .detach();
        // Persists as you type (debounced, off the UI thread).
        cx.subscribe(&default_cmd_input, |this, e, ev, cx| {
            if !matches!(ev, EditorEvent::Changed) {
                return;
            }
            let text = e.read(cx).text().trim().to_string();
            if this.agents.cfg.command != text {
                this.agents.cfg.command = text;
                this.agents_save(cx);
            }
        })
        .detach();
        // Reopen where you left off; else the first space.
        let selected = cfg
            .selected
            .clone()
            .filter(|w| cfg.space_of(w).is_some())
            .or_else(|| {
                cfg.spaces
                    .iter()
                    .find(|s| !s.scratch)
                    .map(|s| s.path.clone())
            });
        Self {
            selected,
            cfg,
            branches: std::collections::HashMap::new(),
            git_spaces: std::collections::HashSet::new(),
            git: std::collections::HashMap::new(),
            git_refreshing: false,
            side_tab: SideTab::Code,
            pr_activity: std::collections::HashMap::new(),
            #[cfg(feature = "terminal")]
            pr_activity_at: std::collections::HashMap::new(),
            #[cfg(feature = "terminal")]
            pr_read: std::collections::HashMap::new(),
            #[cfg(feature = "terminal")]
            pr_recovered: std::collections::HashSet::new(),
            issues: std::collections::HashMap::new(),
            issue_filter: kyde_git::github::IssueFilter::default(),
            pr_filter: kyde_git::github::PrFilter::default(),
            gh_query,
            gh_query_gen: 0,
            gh_fetched: std::collections::HashMap::new(),
            gh_scope: None,
            gh_filter_sel: ui::SelectState::new(cx),
            gh_selected: None,
            gh_detail: None,
            gh_body: cx.new(|cx| mdview::MarkdownView::new("", None, cx)),
            gh_pr_tab: PrTab::Conversation,
            gh_cards: Vec::new(),
            gh_unresolved: Vec::new(),
            gh_talk: None,
            #[cfg(feature = "terminal")]
            feedback: std::collections::HashMap::new(),
            gh_comment: cx.new(|cx| {
                let mut e = CodeEditor::new(cx, String::new(), Lang::PlainText, "Leave a comment");
                e.soft_wrap = true;
                e.set_scroll_handle(gh_comment_scroll.clone());
                e
            }),
            gh_comment_scroll,
            gh_reply: cx.new(|cx| CodeEditor::single_line(cx, "Reply…")),
            gh_reply_to: None,
            gh_posting: false,
            gh_merge: std::collections::HashMap::new(),
            merge_method: None,
            gh_merge_sel: ui::SelectState::new(cx),
            merge_armed: false,
            window_active: true,
            last_sound: None,

            hooks_polling: false,
            sub_shown: None,
            sub_scroll: ScrollHandle::new(),
            done_subs: Vec::new(),
            hooks_synced: false,
            renaming: None,
            rename_input: cx.new(|cx| CodeEditor::single_line(cx, "Name")),
            sidebar_hidden: false,
            hosts_restored: false,
            hosts_scanning: false,
            closed_hosts: std::collections::HashSet::new(),
            scrollback: cx.new(|cx| {
                let mut e = CodeEditor::new(cx, String::new(), Lang::PlainText, "");
                e.fill_height = true;
                e
            }),
            hovered_row: None,
            gh_diff: None,
            prs: std::collections::HashMap::new(),
            contexts: std::collections::HashMap::new(),
            context_open: false,
            removing: None,
            #[cfg(feature = "terminal")]
            closing: Vec::new(),
            hiding: std::collections::HashSet::new(),
            #[cfg(feature = "terminal")]
            restored: std::collections::HashSet::new(),
            #[cfg(feature = "terminal")]
            closed: std::collections::HashSet::new(),
            main_sync: std::collections::HashMap::new(),
            merged: std::collections::HashMap::new(),
            open_prs: std::collections::HashMap::new(),
            #[cfg(feature = "terminal")]
            sweeping: false,
            #[cfg(feature = "terminal")]
            cleanup_checked: std::collections::HashSet::new(),
            #[cfg(feature = "terminal")]
            cleanup_tabs: std::collections::HashSet::new(),
            #[cfg(feature = "terminal")]
            cleanup_subs: std::collections::HashSet::new(),
            #[cfg(feature = "terminal")]
            approved: ApprovedList::default(),
            #[cfg(feature = "terminal")]
            prs_screen: false,
            #[cfg(feature = "terminal")]
            bulk: BulkTargets::default(),
            #[cfg(feature = "terminal")]
            bulk_skip: std::collections::HashSet::new(),
            #[cfg(feature = "terminal")]
            bulk_folded: std::collections::HashSet::new(),
            #[cfg(feature = "terminal")]
            bulk_checking: std::collections::HashSet::new(),
            main_syncing: false,
            main_synced_at: None,
            sidebar_w: 330.0,
            #[cfg(feature = "terminal")]
            tabs: std::collections::HashMap::new(),
            #[cfg(feature = "terminal")]
            find: AgentFind::default(),
            creating: Vec::new(),
            rereviewing: std::collections::HashSet::new(),
            drag: None,
            #[cfg(feature = "terminal")]
            tab_drag: ui::reorder::Reorder::default(),
            issue_prompt_input,
            review_prompt_input,
            rereview_prompt_input,
            note: None,
            default_cmd_input,
            setup_focused: false,
            save_gen: 0,
            #[cfg(feature = "terminal")]
            ticking: false,
            focus_pending: false,
            autostarted: false,
            contexts_loaded: false,
            ci: CiView::new(),
            own_use: OwnUse::default(),
        }
    }
}

/// The Browse (code) view's state, grouped out of the `Kyde` god-struct: the folder tree,
/// the editor tabs (incl. the VS Code-style preview tab), the file editor entity, and the
/// markdown split. Built via [`BrowseView::new`], which wires the editor's autosave
/// subscription.
struct BrowseView {
    /// All tracked+untracked files (git) or the filesystem walk (non-git) — the tree's data.
    all_files: Vec<PathBuf>,
    /// User-created folders still EMPTY on disk — file-derived trees can't see them,
    /// so they're merged into the tree explicitly (pruned once they gain a file or
    /// disappear; cleared on project switch).
    extra_dirs: Vec<PathBuf>,
    /// The lazy dir→children folder-tree model built from `all_files`.
    tree: tree::Tree,
    /// Directories currently expanded in the tree.
    expanded: std::collections::HashSet<PathBuf>,
    /// Width of the file-tree pane, drag-resizable via the divider.
    tree_width: f32,
    /// True when the file tree is minimized to a thin strip (the `−` button).
    tree_collapsed: bool,
    /// The active editor tab (`None` = nothing open).
    open_path: Option<PathBuf>,
    /// Open editor tabs, left→right in open order. `open_path` = the active one.
    open_tabs: Vec<PathBuf>,
    /// VS Code-style *preview* tab: at most one tab is temporary, shown in italics. A
    /// single-click in the tree opens here, reusing this same slot for the next single-click;
    /// a double-click (or editing the file) promotes it to a permanent tab (`= None`).
    preview_tab: Option<PathBuf>,
    /// A tab being dragged to a new place in the strip.
    tab_drag: ui::reorder::Reorder<PathBuf>,
    /// Project-scoped scratch files (absolute paths, outside the repo), shown in the tree.
    scratches: Vec<PathBuf>,
    /// Scroll position of the (horizontally scrollable) tab strip, so opening a
    /// tab that's off-screen can scroll it into view.
    tab_scroll: ScrollHandle,
    /// Highlighted row in the tree (file OR folder); drives the breadcrumb.
    /// Distinct from `open_path` so selecting a folder doesn't change the editor.
    selected_path: Option<PathBuf>,
    /// Cmd-clicked FILE rows (ordered). Exactly two → the right-click menu
    /// offers "Compare Selected" (issue #42). Cleared by any plain click.
    multi_selected: Vec<PathBuf>,
    /// Visited-file history for ⌘⌥←/⌘⌥→ back/forward navigation.
    nav_history: Vec<PathBuf>,
    /// Current position in `nav_history` (points at the open file's entry).
    nav_index: usize,
    /// True while back/forward itself opens a file, so the open doesn't record
    /// a new history entry (which would truncate the forward branch).
    nav_suppress: bool,
    /// Import targets the external-defs index was last computed for — the
    /// cheap change gate (recompute only when the buffer's import set changes).
    ext_defs_targets: Vec<String>,
    /// Generation counter for the external-defs background job (stale results
    /// from a superseded compute are dropped).
    ext_defs_gen: u64,
    /// Scroll position of the tree, so "Select Opened File in Tree" can scroll an
    /// off-screen row into view.
    tree_scroll: ScrollHandle,
    /// The file editor entity.
    editor: Entity<CodeEditor>,
    /// Scroll handle for the editor pane — drives the hover scrollbars.
    editor_scroll: ScrollHandle,
    /// Zoom + pan of the image preview an image tab shows.
    image_zoom: ImageZoom,
    /// Vertical scroll handle for the markdown split's code (left) pane.
    md_editor_scroll: ScrollHandle,
    /// Vertical scroll handle for the markdown split's rendered preview (right) pane.
    md_preview_scroll: ScrollHandle,
    /// Persistent selectable rendered-markdown view (holds the preview's text selection).
    md_view: Option<gpui::Entity<mdview::MarkdownView>>,
    /// Editor pane width (px) of the markdown side-by-side split (drag-resizable).
    md_editor_w: f32,
    /// Cut/Copy clipboard for the file tree (issue #67). `None` = nothing copied; a paste
    /// then falls back to the OS clipboard (Finder file copies, image data).
    clipboard: Option<TreeClip>,
    /// Keyboard focus of the file tree (arrows walk/fold it, ⏎ opens — issue #81).
    tree_focus: FocusHandle,
}

/// A pending cut/copy of tree paths (issue #67). `cut` moves on paste; otherwise it copies.
#[derive(Clone)]
struct TreeClip {
    /// The rel paths that were cut/copied.
    paths: Vec<PathBuf>,
    /// True for a cut (paste moves + clears the clipboard); false for a copy.
    cut: bool,
}

impl BrowseView {
    /// Build the file editor + wire its autosave subscription: every real edit persists to
    /// disk immediately (no Save button). Gated on `dirty` so loading a file (`set_content`
    /// emits `Changed` with `dirty=false`) doesn't rewrite it.
    fn new(cx: &mut Context<Kyde>) -> Self {
        // No placeholder: an empty open file should read as empty, not show prompt text.
        let editor = cx.new(|cx| CodeEditor::new(cx, String::new(), Lang::PlainText, ""));
        cx.subscribe(&editor, |this, _e, ev, cx| match ev {
            EditorEvent::Changed if this.browse.editor.read(cx).dirty => {
                // Editing a preview (temporary) tab promotes it to a permanent tab — VS Code
                // behaviour, so the edit survives the next single-click elsewhere.
                if this.browse.preview_tab.is_some()
                    && this.browse.preview_tab == this.browse.open_path
                {
                    this.browse.preview_tab = None;
                }
                this.autosave(cx);
                // Import lines changed → re-index the imported files' definitions
                // (cheap target-set comparison; the compute itself is background).
                this.refresh_external_defs(cx);
            }
            // ⌘-click on an import link → resolve against the project file list
            // and open the target (issue #26).
            EditorEvent::OpenImport(link) => this.open_import_link(link.clone(), cx),
            // ⌘-click on a USE of an imported symbol → open its file and land
            // on the definition.
            EditorEvent::OpenSymbol { link, name } => {
                this.open_import_symbol(link.clone(), name.clone(), cx);
            }
            // ⌘-click on a pre-resolved external definition (imported-files
            // index) → open the file at the definition.
            EditorEvent::OpenDefinition { path, range } => {
                this.open_definition_at(path.clone(), range.clone(), cx);
            }
            EditorEvent::Changed => {}
        })
        .detach();
        Self {
            all_files: Vec::new(),
            extra_dirs: Vec::new(),
            tree: tree::Tree::default(),
            // Root folder starts expanded so the tree shows on open.
            expanded: std::collections::HashSet::from([PathBuf::new()]),
            tree_width: 320.0,
            tree_collapsed: false,
            open_path: None,
            open_tabs: Vec::new(),
            preview_tab: None,
            tab_drag: ui::reorder::Reorder::default(),
            scratches: Vec::new(),
            tab_scroll: ScrollHandle::new(),
            selected_path: None,
            multi_selected: Vec::new(),
            nav_history: Vec::new(),
            nav_index: 0,
            nav_suppress: false,
            ext_defs_targets: Vec::new(),
            ext_defs_gen: 0,
            tree_scroll: ScrollHandle::new(),
            editor,
            editor_scroll: ScrollHandle::new(),
            image_zoom: ImageZoom::default(),
            md_editor_scroll: ScrollHandle::new(),
            md_preview_scroll: ScrollHandle::new(),
            md_view: None,
            md_editor_w: 480.0,
            clipboard: None,
            tree_focus: cx.focus_handle(),
        }
    }
}

/// The Commit view's state, grouped out of the `Kyde` god-struct: the changed-files
/// checkbox tree, the commit-message editor, and the view chrome. The changed-files *data*
/// (`files`/`selected`) stays on `Kyde` — it's repo status written by `refresh` and read
/// by Browse (tab colors) and rollback too, not commit-view-private UI.
struct CommitView {
    /// Changed files highlighted as a group in the commit list (e.g. after a folder
    /// "Commit" picks every change under it). Cleared on a plain single-file click.
    focus: std::collections::HashSet<PathBuf>,
    /// Changed files as a folder tree.
    tree: tree::Tree,
    /// Expanded dirs in that tree.
    expanded: std::collections::HashSet<PathBuf>,
    /// Which changed files are checked-to-commit.
    checked: std::collections::HashSet<PathBuf>,
    /// Per-file hunks unticked in the diff gutter (by hunk index) — those changes stay out
    /// of the commit (partial commit). Absent/empty = the whole file commits. Cleared per
    /// file on re-diff (indices shift with edits) and wholesale after a commit.
    excluded_hunks: std::collections::HashMap<PathBuf, std::collections::HashSet<usize>>,
    /// The commit-message editor, and its box's scroll (a long message scrolls in the box).
    editor: Entity<CodeEditor>,
    msg_scroll: ScrollHandle,
    /// Set by `enter_commit`; `render_commit` consumes it to focus the commit-message input
    /// on the next frame (deferred so the editor element is in the tree first), so opening
    /// the Commit view drops the caret straight into the message box.
    focus_msg: bool,
    /// Changed-files filter (single-line search above the file list).
    search: Entity<CodeEditor>,
    /// True when the changed-files panel is minimized to a thin strip (its `−` button),
    /// giving the side-by-side diff the full width.
    collapsed: bool,
    /// True while a `git commit` is in flight (disables the button, shows "Committing…").
    committing: bool,
    /// A hunk revert may have left nothing to commit: the next status read
    /// (`apply_snapshot`) leaves the Commit view if so.
    exit_if_clean: bool,
    /// Why "Initialize Git Repository" asked first: the confirmation's (title, text).
    init_warning: Option<(&'static str, &'static str)>,
    /// Keyboard focus of the changed-files tree (arrows, space ticks, ⏎ — issue #81).
    tree_focus: FocusHandle,
    /// The tree's keyboard cursor when it's on a FOLDER (`None` = on the selected file).
    dir_cursor: Option<PathBuf>,
    /// Scroll position of the changed-files tree (keeps the keyboard cursor in view).
    tree_scroll: ScrollHandle,
    /// Keyboard focus of the Push tab's file list.
    push_focus: FocusHandle,
}

impl CommitView {
    /// Build the commit-message editor + the changed-files search box (with its live-filter
    /// subscription).
    fn new(cx: &mut Context<Kyde>) -> Self {
        let msg_scroll = ScrollHandle::new();
        let editor = cx.new(|cx| {
            let mut e = CodeEditor::new(cx, String::new(), Lang::PlainText, "Commit message…");
            e.soft_wrap = true; // wrap long commit messages instead of running off the box
            e.set_scroll_handle(msg_scroll.clone());
            e
        });
        let search = cx.new(|cx| CodeEditor::single_line(cx, "Search files…"));
        cx.subscribe(&search, |_this, _e, ev, cx| {
            if matches!(ev, EditorEvent::Changed) {
                cx.notify();
            }
        })
        .detach();
        Self {
            focus: std::collections::HashSet::new(),
            tree: tree::Tree::default(),
            expanded: std::collections::HashSet::new(),
            checked: std::collections::HashSet::new(),
            excluded_hunks: std::collections::HashMap::new(),
            editor,
            msg_scroll,
            focus_msg: false,
            search,
            collapsed: false,
            committing: false,
            exit_if_clean: false,
            init_warning: None,
            tree_focus: cx.focus_handle(),
            dir_cursor: None,
            tree_scroll: ScrollHandle::new(),
            push_focus: cx.focus_handle(),
        }
    }
}

/// The side-by-side diff panes' state, grouped out of the `Kyde` god-struct: the two
/// editor entities (left = base, read-only; right = working copy, editable + live-saving),
/// the diffed file, the computed diff model, and the pane geometry. (Syntax colouring lives
/// in each editor, highlighted as its content is set.)
/// Shared by the commit view, the history view, the push modal, and the Show-Diff window.
struct DiffPanes {
    /// The computed line/word diff between `base` and the right pane.
    current: Option<FileDiff>,
    /// Base (before) pane — read-only, line numbers on the right toward the gutter.
    left: Entity<CodeEditor>,
    /// Working (after) pane — editable; edits debounce into `diff_autosave`.
    right: Entity<CodeEditor>,
    /// The file the panes are showing (`None` disables the autosave — e.g. binary files).
    path: Option<PathBuf>,
    /// Selected file is an image → previewed as an image instead of a text diff. Kept
    /// separate from `path` (which stays `None` for binary files) so the diff autosave
    /// never fires and truncates the image to empty.
    image: Option<PathBuf>,
    /// Zoom + pan of that image's preview.
    image_zoom: ImageZoom,
    /// Read-only diff (push/history views) — suppresses the gutter chevrons + autosave.
    readonly: bool,
    /// Base (HEAD/index) text of the diffed file, kept so we can re-diff live as the
    /// right (working) pane is edited without re-reading git each keystroke.
    base: String,
    /// Shared 2D scroll for BOTH panes (single element each → gpui axis-locks the wheel;
    /// both panes track it → aligned in both axes).
    scroll: ScrollHandle,
    /// Left pane's fraction of the diff island width (the draggable center divider sets it).
    split: f32,
    /// Bumped on every right-pane edit; the debounced autosave only fires when its captured
    /// generation still matches (so we don't spawn `git status` + re-diff per keystroke).
    edit_gen: u64,
}

impl DiffPanes {
    /// Build both diff editors and wire the right (working) pane's debounced autosave:
    /// typing fires `Changed` per keystroke, but the save + `git status` + full re-diff are
    /// expensive (subprocess!), so they only run after the last keystroke settles.
    fn new(cx: &mut Context<Kyde>) -> Self {
        let left = cx.new(|cx| {
            let mut e = CodeEditor::read_only(cx, String::new(), Lang::PlainText);
            e.gutter_right = true;
            e
        });
        let right = cx.new(|cx| CodeEditor::new(cx, String::new(), Lang::PlainText, ""));
        cx.subscribe(&right, |this, _e, ev, cx| {
            if matches!(ev, EditorEvent::Changed) && this.diff.right.read(cx).dirty {
                this.diff.edit_gen = this.diff.edit_gen.wrapping_add(1);
                let gen = this.diff.edit_gen;
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(app::DIFF_EDIT_DEBOUNCE)
                        .await;
                    this.update(cx, |this, cx| {
                        if this.diff.edit_gen == gen {
                            this.diff_autosave(cx);
                        }
                    })
                    .ok();
                })
                .detach();
            }
        })
        .detach();
        Self {
            current: None,
            left,
            right,
            path: None,
            image: None,
            image_zoom: ImageZoom::default(),
            readonly: false,
            base: String::new(),
            scroll: ScrollHandle::new(),
            split: 0.5,
            edit_gen: 0,
        }
    }
}

/// Which pair of merge sides the resolve window is comparing. `MergeView3` = the default
/// 3-pane merge; the rest are `IntelliJ`'s "Compare Contents" 2-pane modes (Left = yours,
/// Middle = the live result, Right = theirs, Base = the common ancestor).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MergeCompare {
    /// The 3-pane merge view (yours | result | theirs).
    MergeView3,
    LeftMiddle,
    RightMiddle,
    LeftRight,
    BaseLeft,
    BaseMiddle,
    BaseRight,
}

impl MergeCompare {
    /// Dropdown order + labels (the 3-pane view first, then the 2-pane pairs).
    pub(crate) const ALL: &'static [(MergeCompare, &'static str)] = &[
        (MergeCompare::MergeView3, "Merge (3-pane)"),
        (MergeCompare::LeftMiddle, "Left and Middle"),
        (MergeCompare::RightMiddle, "Right and Middle"),
        (MergeCompare::LeftRight, "Left and Right"),
        (MergeCompare::BaseLeft, "Base and Left"),
        (MergeCompare::BaseMiddle, "Base and Middle"),
        (MergeCompare::BaseRight, "Base and Right"),
    ];
}

/// Merge-conflict resolution state: the in-progress banner, the conflicts-list stage
/// (files + what each side did), and the 3-pane resolve stage (ours | result | theirs,
/// each its own read-only `CodeEditor` sharing one scroll).
struct MergeView {
    /// `MERGE_HEAD`'s friendly name from the last [`app::RepoSnapshot`] — `Some` = a merge
    /// is in progress (ours or an external `git merge`/`pull`), drives the banner.
    in_progress: Option<String>,
    /// Branch named when the merge was initiated from the branch popup — the label used
    /// before the next snapshot lands (and the friendlier of the two).
    source: Option<String>,
    /// Conflicted files of the in-progress merge + what each side did (the list columns).
    files: Vec<git::ConflictEntry>,
    /// Files already resolved + staged from the window this session.
    resolved: std::collections::HashSet<PathBuf>,
    /// Selected row of the conflicts LIST stage (drives Accept Yours/Theirs/Merge…).
    list_sel: Option<usize>,
    /// Index into `files` of the file open in the RESOLVE stage (`None` = list stage).
    selected: Option<usize>,
    /// The 3-way model for the selected file.
    model: Option<kyde_diff::merge::Merge3>,
    /// Per-chunk resolution state, indexed by chunk (every non-stable chunk consults it —
    /// clean chunks start pending; the "apply non-conflicting" toolbar bulk-applies them).
    res: Vec<kyde_diff::merge::Resolution>,
    /// Each chunk's line range in the CURRENT result text (recomputed with `res` — see
    /// `reload_merge_result`), so the render pass never rebuilds the result.
    res_ranges: Vec<std::ops::Range<usize>>,
    /// Cached index stages of the selected file (1/2/3) — feeds the model, the whole-file
    /// accepts, and the Compare Contents pairs without re-shelling git.
    base_text: String,
    /// See `base_text` (stage 2 — ours).
    ours_text: String,
    /// See `base_text` (stage 3 — theirs).
    theirs_text: String,
    /// How lines are compared (exact / trim / ignore-all-whitespace).
    ws: kyde_diff::merge::WhitespaceMode,
    /// The whitespace dropdown.
    ws_sel: ui::SelectState,
    /// Which contents the resolve stage is showing (3-pane merge or a 2-pane pair).
    compare: MergeCompare,
    /// The Compare Contents dropdown.
    compare_sel: ui::SelectState,
    /// Left pane: the current branch's version ("yours").
    ours: Entity<CodeEditor>,
    /// Center pane: the live merge result (rebuilt as conflicts are resolved).
    result: Entity<CodeEditor>,
    /// Right pane: the incoming branch's version ("theirs").
    theirs: Entity<CodeEditor>,
    /// The two panes of a Compare Contents pair (kept separate from the merge panes so
    /// switching back to the 3-pane view never reloads/clobbers them).
    cmp_l: Entity<CodeEditor>,
    /// See `cmp_l`.
    cmp_r: Entity<CodeEditor>,
    /// Shared 2D scroll for the three merge panes (keeps the aligned rows in sync).
    scroll: ScrollHandle,
    /// Shared scroll for the two compare panes.
    cmp_scroll: ScrollHandle,
    /// A merge / abort / commit git op in flight (disables the window's buttons).
    busy: bool,
    /// Transient success note ("Merged X into Y", "Already up to date") — a neutral
    /// banner (the op-error banner is for failures), dismissed by its × button.
    note: Option<String>,
}

impl MergeView {
    fn new(cx: &mut Context<Kyde>) -> Self {
        let mk = |cx: &mut Context<Kyde>| {
            cx.new(|cx| {
                let mut e = CodeEditor::read_only(cx, String::new(), Lang::PlainText);
                e.line_numbers = true;
                e
            })
        };
        Self {
            in_progress: None,
            source: None,
            files: Vec::new(),
            resolved: std::collections::HashSet::new(),
            list_sel: None,
            selected: None,
            model: None,
            res: Vec::new(),
            res_ranges: Vec::new(),
            base_text: String::new(),
            ours_text: String::new(),
            theirs_text: String::new(),
            // Default to ignoring whitespace: formatting-only divergence shouldn't read
            // as a conflict (switchable per-file from the toolbar dropdown).
            ws: kyde_diff::merge::WhitespaceMode::IgnoreAll,
            ws_sel: ui::SelectState::new(cx),
            compare: MergeCompare::MergeView3,
            compare_sel: ui::SelectState::new(cx),
            ours: mk(cx),
            result: mk(cx),
            theirs: mk(cx),
            cmp_l: mk(cx),
            cmp_r: mk(cx),
            scroll: ScrollHandle::new(),
            cmp_scroll: ScrollHandle::new(),
            busy: false,
            note: None,
        }
    }
}

/// Self-update state, grouped out of the `Kyde` god-struct: the newer release on offer, the
/// in-flight download, and when GitHub was last asked (a window refocus rechecks once stale).
#[derive(Default)]
struct SelfUpdate {
    /// A newer release found on GitHub (drives the update banner); `None` = up to date / unknown.
    available: Option<update::Release>,
    /// True while a download-swap is in flight (disables the button, shows progress).
    updating: bool,
    /// When the last release check started; `None` = never.
    checked_at: Option<std::time::Instant>,
    /// The version whose banner was dismissed — a recheck only re-raises a newer one.
    dismissed: Option<String>,
}

/// Remote-sync state (push/pull/fetch vs `origin`), grouped out of the `Kyde` god-struct:
/// the ahead/behind counts, the in-flight operation flags, and what a push would send.
/// Named `SyncState` (not `Sync`) so it doesn't shadow the `std::marker::Sync` trait.
struct SyncState {
    /// Commits ahead of the push base — the status-bar Push badge. `None` = unborn HEAD.
    ahead: Option<usize>,
    /// Commits behind the upstream — the status-bar Pull badge. `None` = no upstream.
    behind: Option<usize>,
    /// True while a push is in flight (disables the button, shows "Pushing…").
    pushing: bool,
    /// True while a pull is in flight.
    pulling: bool,
    /// True while a fetch is in flight.
    fetching: bool,
    /// Last push/pull failure message (also carried into the op-error banner).
    push_msg: Option<String>,
    /// Files a push would send (the Push tab's list + count badge), kept live by `refresh`.
    push_files: Vec<ChangedFile>,
    /// The revision a push is measured against (see `Repo::push_base`).
    push_base: String,
    /// Selected file index in the Push tab's list.
    push_selected: Option<usize>,
    /// Folder tree of `push_files` (Push tab + Push window), rebuilt by `set_push_files`.
    push_tree: tree::Tree,
    /// Expanded dirs in the push tree (`""` = the root row).
    push_expanded: std::collections::HashSet<PathBuf>,
    /// The push tree's keyboard cursor when it's on a FOLDER (`None` = on the selected file).
    push_dir_cursor: Option<PathBuf>,
    /// Scroll position of the push tree (keeps the keyboard cursor in view).
    push_scroll: ScrollHandle,
}

impl SyncState {
    fn new() -> Self {
        Self {
            ahead: None,
            behind: None,
            pushing: false,
            pulling: false,
            fetching: false,
            push_msg: None,
            push_files: Vec::new(),
            push_base: String::new(),
            push_selected: None,
            push_tree: tree::Tree::default(),
            push_expanded: std::collections::HashSet::new(),
            push_dir_cursor: None,
            push_scroll: ScrollHandle::new(),
        }
    }

    /// Replace the files a push would send. The tree is only rebuilt (fully expanded, like
    /// the Commit tree) when the set of paths changes, so a periodic refresh doesn't undo
    /// the user's folder collapses.
    fn set_push_files(&mut self, files: Vec<ChangedFile>) {
        let same = files.len() == self.push_files.len()
            && files
                .iter()
                .zip(&self.push_files)
                .all(|(a, b)| a.path == b.path);
        self.push_files = files;
        if same {
            return;
        }
        let paths: Vec<PathBuf> = self.push_files.iter().map(|f| f.path.clone()).collect();
        self.push_tree = tree::Tree::build(&paths);
        self.push_dir_cursor = None;
        self.push_expanded.clear();
        self.push_expanded.insert(PathBuf::new());
        for p in &paths {
            for anc in p.ancestors().skip(1) {
                self.push_expanded.insert(anc.to_path_buf());
            }
        }
    }
}

/// FPS monitor state (toggled from the Kyde menu), grouped out of the `Kyde` god-struct:
/// smoothed frames-per-second + the throttled snapshot the overlay displays.
struct Fps {
    /// Whether the FPS overlay is shown (persisted across launches).
    show: bool,
    /// Smoothed frames-per-second, updated every frame.
    value: f32,
    /// Throttled snapshot of `value` — the number the overlay displays, held steady for a
    /// readable beat rather than re-rendering a blurred number every frame.
    shown: f32,
    /// Time of the previous frame (drives the per-frame delta).
    last: Option<std::time::Instant>,
    /// Throttle timer for the `shown` snapshot (~5/sec).
    shown_at: Option<std::time::Instant>,
}

struct Kyde {
    /// None = no project open → the Projects landing view.
    repo_root: Option<PathBuf>,
    /// `(project root, its git toplevel)` from the last status read — what `repo()` opens
    /// without re-running `git rev-parse`. The toplevel is `None` for a plain folder.
    repo_top: Option<(PathBuf, Option<PathBuf>)>,
    /// Roots of every open project, in tab order. The active one == `repo_root`. Project tabs
    /// render only when this holds more than one. Empty ⇔ `repo_root` is None (landing view).
    open_projects: Vec<PathBuf>,
    /// Saved per-project UI state for the *inactive* tabs (keyed by root). See `ProjectSession`.
    project_sessions: std::collections::HashMap<PathBuf, ProjectSession>,
    mode: Mode,
    focus_handle: FocusHandle,
    keymap: Keymap,
    plugins: Plugins,
    /// Packs the user dismissed via "Ignore extension" (session-only, suppresses the banner).
    ignored_packs: std::collections::HashSet<&'static str>,

    // Projects landing
    recents: Recents,
    project_search: Entity<CodeEditor>,
    /// Keyboard highlight in the Projects landing list (index into the filtered recents).
    projects_hl: Option<usize>,

    // Commit mode
    files: Vec<ChangedFile>,
    /// Per-file `(added, removed)` line counts (numstat), refreshed with `files`. Files
    /// absent here (binaries) just render without the count.
    stats: std::collections::HashMap<PathBuf, (usize, usize)>,
    /// `files` lists only the first `git::UNTRACKED_CAP` untracked files — more exist
    /// (the status bar says so).
    untracked_capped: bool,
    selected: Option<usize>,
    /// Commit view (checkbox tree, message editor, chrome) — grouped into one sub-struct
    /// (see `CommitView`).
    commit: CommitView,
    /// Side-by-side diff panes (both editors, the diff model + cached spans, geometry) —
    /// grouped into one sub-struct (see `DiffPanes`).
    diff: DiffPanes,
    /// The single in-flight divider drag, if any: which divider + the grab offset captured at
    /// mouse-down (cursor coord minus the divider's position). One field for every divider —
    /// see `Divider` and `Kyde::drag_divider`.
    divider_drag: Option<(Divider, f32)>,
    /// Active scrollbar-thumb drag (which scroll handle, axis, grab cursor, grab offset).
    /// Carries the `ScrollHandle` so the shared scrollbar works on any scrollable view.
    sb_drag: Option<SbDrag>,
    /// Per-view snapshot of the dims the scrollbars were last drawn with, so a layout change
    /// schedules exactly one follow-up frame (scroll metrics are only known *after* a paint, so
    /// the first frame after open/resize is stale). Keyed by view; converges, no redraw loop.
    scroll_dims: std::collections::HashMap<SbView, ScrollDims>,
    /// One-shot: has the Projects search box been auto-focused since the landing appeared?
    /// Reset while a project is open, so returning to the landing re-focuses search.
    projects_search_focused: bool,

    // Browse mode — folder tree + editor tabs + file editor + markdown split, all grouped
    // into one sub-struct (see `BrowseView`).
    browse: BrowseView,

    // In-editor find / replace bar — all its state grouped into one sub-struct (see `FindBar`).
    // Targets whichever editor was focused when it opened (`find.target`).
    find: FindBar,
    /// FPS monitor state — grouped into one sub-struct (see `Fps`).
    fps: Fps,

    // Overlays
    /// Go-to-File / Find-in-Files / Actions overlay state — grouped into one sub-struct
    /// (see `Finder`).
    finder: Finder,
    /// First-run / reopened keymap-picker overlay — grouped into one sub-struct
    /// (see `Onboarding`).
    onboarding: Onboarding,
    /// Language-pack manager: a native modal window (like Rollback/Push), + its search box.
    plugins_win: Option<gpui::WindowHandle<ModalWindow>>,
    plugins_query: Entity<CodeEditor>,
    /// Font specimen modal window: the bundled families at each weight, large preview lines.
    fonts_win: Option<gpui::WindowHandle<ModalWindow>>,
    /// "Clear Data & Restart" confirmation — a native modal window (native-menu action).
    clear_data_win: Option<gpui::WindowHandle<ModalWindow>>,
    /// "Clear Local History" confirmation — wipes the open project's snapshot store.
    clear_lh_win: Option<gpui::WindowHandle<ModalWindow>>,
    /// "Initialize Git Repository" confirmation, for a home folder or a huge one.
    git_init_win: Option<gpui::WindowHandle<ModalWindow>>,
    /// Agents view: the "Remove worktree?" confirmation window.
    remove_wt_win: Option<gpui::WindowHandle<ModalWindow>>,
    scrollback_win: Option<gpui::WindowHandle<ModalWindow>>,
    /// Agents view: the Clean Up window.
    cleanup_win: Option<gpui::WindowHandle<ModalWindow>>,
    /// Agents view: the "Close tab?" confirmation window.
    close_tabs_win: Option<gpui::WindowHandle<ModalWindow>>,
    /// Agents view: the monitor of Kyde's own Claude calls.
    own_use_win: Option<gpui::WindowHandle<ModalWindow>>,
    /// "What's New" changelog — a native modal window mirroring GitHub Releases (issue #71).
    changelog_win: Option<gpui::WindowHandle<ModalWindow>>,
    /// Its state: the fetched release list, the selected row, and the markdown pane.
    changelog: ChangelogView,
    /// Settings — a native modal window with a category sidebar (Appearance/Keymap/…).
    settings_win: Option<gpui::WindowHandle<ModalWindow>>,
    /// Which Settings category the sidebar has selected.
    settings_section: SettingsSection,
    /// The Appearance → Theme select dropdown.
    settings_theme: ui::SelectState,
    /// Appearance → Match desktop and Terminal (Linux).
    #[cfg(target_os = "linux")]
    desktop_look: DesktopLook,
    /// The Keymap section's shortcut editor (recording state + last change's note).
    keymap_editor: KeymapEditor,
    /// Cached `(path, registered family name)` for the open font file's preview.
    font_preview: Option<(PathBuf, SharedString)>,
    /// Frame counter driving the welcome-screen ASCII shimmer (bumped each animation frame).
    welcome_frame: u32,
    /// Contents of `crash.log` if the previous run crashed — drives the report banner.
    pending_crash: Option<String>,
    /// A native folder picker (Open / New Project / Add space) or Save As panel is open:
    /// another press waits for it, since off macOS it doesn't block Kyde
    /// (`Kyde::prompt_folder`, `Kyde::save_as`).
    folder_picker_open: bool,
    /// Last failed git operation (commit/push/rollback/branch/checkout/status), surfaced
    /// in a dismissible banner so a silent failure never looks like success. Cleared on
    /// the next successful `refresh`. `None` = no outstanding error.
    op_error: Option<String>,
    /// An operation error raised alongside a `refresh` (rollback/pull/fetch/push/branch),
    /// stashed here instead of `op_error` because `refresh` is now asynchronous: the
    /// background status read clears `op_error` on success, which would wipe a message set
    /// synchronously right after. `apply_snapshot` re-applies this once, after the clear, so
    /// the message survives exactly that refresh cycle (matching the old synchronous order).
    pending_error: Option<String>,
    /// Open right-click context menu, if any.
    context_menu: Option<ContextMenu>,
    /// The open menu panel's focus (it takes the keyboard while open — issue #81).
    menu_focus: FocusHandle,
    /// A menu just opened: focus it on the hosting window's next render.
    menu_focus_pending: bool,
    /// What had focus before the menu took it — restored when the menu closes.
    menu_return_focus: Option<FocusHandle>,
    /// The main window's bounds, refreshed each frame in `impl Render for Kyde`.
    main_window_bounds: Option<gpui::WindowBounds>,
    /// The main window itself, likewise: where a pick made in the Actions window (a window of
    /// its own on macOS) is carried out.
    main_window: Option<gpui::AnyWindowHandle>,
    /// The main window's title-bar state (client-side decorations off macOS), refreshed each
    /// frame in `impl Render for Kyde`.
    chrome: chrome::WindowChrome,
    /// True when the main window is showing the full-screen Show-Diff view (rollback/push diff).
    /// It replaces the normal mode content and reuses the inline `render_diff`, so it inherits
    /// all editor functionality (find, divider drag, scroll). Escape / the Back button exits.
    diff_view_open: bool,
    /// Rollback — its own native OS window (real titlebar + traffic lights). `None` closed.
    rollback_win: Option<gpui::WindowHandle<ModalWindow>>,
    /// "Create New Branch" dialog — its own native window. The name is typed into
    /// `branch_query` (reused), with these toggles.
    new_branch_win: Option<gpui::WindowHandle<ModalWindow>>,
    new_branch_checkout: bool,
    new_branch_overwrite: bool,
    rollback_checked: std::collections::HashSet<PathBuf>,
    rollback_delete_added: bool,
    /// Delete-confirmation modal: the (path, `is_dir`) pending deletion.
    delete_target: Option<(PathBuf, bool)>,
    /// New-file / rename modal state + its single-line name input.
    name_prompt: Option<NamePrompt>,
    name_input: Entity<CodeEditor>,

    // Branch switcher (bottom-right status bar + popup)
    /// Whether the open project is inside a git working tree. `false` for a plain folder —
    /// the UI hides every git action (branch chip, git menu items, commit/history) and the
    /// git views explain why instead of offering broken buttons (issue #66).
    is_git: bool,
    /// Current branch name (repo state — read by refresh/history/status bar, hence kept
    /// directly on `Kyde` rather than in `BranchPopup`).
    current_branch: Option<String>,
    /// Branch-switcher popup state (list/remotes/open/query/expanded — see `BranchPopup`).
    branch: BranchPopup,
    /// Worktree-switcher popup state (status-bar chip → dropdown — see `WorktreePopup`).
    worktree: WorktreePopup,
    /// Bumped on every edit; a debounced task only refreshes git status once this
    /// stops changing (so typing stays snappy but status/tab colors catch up).
    refresh_gen: u64,
    /// Remote-sync state (ahead/behind, in-flight push/pull/fetch flags, what a push would
    /// send) — grouped into one sub-struct (see `SyncState`).
    sync: SyncState,
    /// Push confirmation — its own native OS window (`None` closed).
    push_win: Option<gpui::WindowHandle<ModalWindow>>,
    /// Which tab the git (Commit) view is showing — staging changes or pushing commits.
    git_tab: GitTab,

    /// Self-update — the update banner's state (see `SelfUpdate`).
    self_update: SelfUpdate,

    // History (git log) view — all its state grouped into one sub-struct (see `HistoryView`).
    history: HistoryView,

    /// Merge-conflict resolution — its own native window (`ModalKind::Merge`).
    merge_win: Option<gpui::WindowHandle<ModalWindow>>,
    /// Merge state (in-progress banner + the 3-pane resolve window — see `MergeView`).
    merge: MergeView,

    /// Compare-two-files — its own native window (`ModalKind::Compare`).
    compare_win: Option<gpui::WindowHandle<ModalWindow>>,
    /// Compare state (paths + aligned panes — see `CompareView`).
    compare: CompareView,

    /// Local History — its own native window (`ModalKind::LocalHistory`).
    local_history_win: Option<gpui::WindowHandle<ModalWindow>>,
    /// Local-history state: config + the project store + the window (see `LocalHistoryView`).
    lh: LocalHistoryView,

    /// Filesystem watcher on the open project (`FSEvents` on macOS). Its callback forwards
    /// to a debounced `schedule_status_refresh`, so an external create/edit updates git
    /// status + feeds local history without a window refocus. Dropping it stops watching,
    /// so it's kept alive here for the project's lifetime (see `sync_fs_watcher`).
    fs_watcher: Option<notify::RecommendedWatcher>,
    /// The project `fs_watcher` is rooted at — a mismatch with `repo_root` re-arms it.
    watch_root: Option<PathBuf>,
    /// What the OS refused to watch under `watch_root` (Linux: e.g. the inotify watch limit,
    /// a folder Kyde can't read), so the status bar can say live refresh is off or limited.
    /// `None` while watching normally.
    watch_off: Option<app::WatchOff>,

    // Bottom terminal panel — control state + (feature-gated) PTY tab views, grouped into
    // one sub-struct (see `TermState`).
    term: TermState,
    /// The Agents view — spaces → worktrees → agent tabs (`views/agents.rs`).
    agents: AgentsView,
}

/// Which native modal a `ModalWindow` is showing. Each delegates its body back into `Kyde`
/// (the data + actions live there); the window is just a host with a native titlebar.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ModalKind {
    Rollback,
    Push,
    NewBranch,
    Plugins,
    Fonts,
    ClearData,
    Settings,
    /// 3-pane merge-conflict resolution (yours | result | theirs).
    Merge,
    /// Two-file side-by-side compare with an apply gutter (issue #42).
    Compare,
    /// Per-file local-history timeline + snapshot ↔ current diff (issue #7).
    LocalHistory,
    /// "Clear Local History" confirmation (destructive — wipes the project's store).
    ClearLocalHistory,
    /// "Initialize Git Repository" in a home folder or a huge one — asks first.
    ConfirmGitInit,
    /// "What's New": the published releases + their notes (issue #71).
    Changelog,
    /// "Remove worktree?" confirmation (Agents view) — says what would be lost.
    RemoveWorktree,
    /// Agents view: pick which tabs to close; finished ones come pre-ticked.
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    Cleanup,
    /// "Close tab?" confirmation (Agents view) — for tabs whose agent isn't done.
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    CloseTabs,
    /// An agent tab's scrollback in an editor (search it, copy from it).
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    Scrollback,
    /// Agents view: Kyde's own Claude calls this week — what they take of it, and the switch.
    OwnUse,
}

/// Changelog-window state (issue #71): the GitHub release list, which one is showing, and
/// the markdown pane its notes render into. Fetched lazily on first open (see
/// `views/changelog.rs`); a failure leaves `error` set and the list empty.
struct ChangelogView {
    /// Published releases, newest first.
    notes: Vec<update::ReleaseNote>,
    /// Index into `notes` of the release being shown.
    selected: usize,
    /// A fetch is in flight (shows "Loading releases…").
    loading: bool,
    /// Why the last fetch failed / why there's nothing to show (shows Retry + a GitHub link).
    error: Option<String>,
    /// The selected release's notes, rendered as selectable markdown.
    body: Entity<mdview::MarkdownView>,
}

impl ChangelogView {
    fn new(cx: &mut Context<Kyde>) -> Self {
        Self {
            notes: Vec::new(),
            selected: 0,
            loading: false,
            error: None,
            body: cx.new(|cx| mdview::MarkdownView::new("", None, cx)),
        }
    }
}

/// Compare-two-files state (issue #42): the chosen paths, the computed diff, and
/// two read-only aligned panes sharing one scroll — the merge Compare Contents
/// pattern, plus a center gutter that applies hunks either direction.
struct CompareView {
    /// Left file (repo-relative, or absolute for scratches).
    left_path: Option<PathBuf>,
    /// Right file.
    right_path: Option<PathBuf>,
    /// The current diff (left = old, right = new). `None` until both sides load.
    diff: Option<FileDiff>,
    /// Left pane (read-only; applying writes files and reloads).
    left: Entity<CodeEditor>,
    /// Right pane.
    right: Entity<CodeEditor>,
    /// Shared scroll for both panes + the gutter.
    scroll: ScrollHandle,
}

impl CompareView {
    fn new(cx: &mut Context<Kyde>) -> Self {
        let mk = |cx: &mut Context<Kyde>| {
            cx.new(|cx| {
                let mut e = CodeEditor::read_only(cx, String::new(), Lang::PlainText);
                e.line_numbers = true;
                e
            })
        };
        Self {
            left_path: None,
            right_path: None,
            diff: None,
            left: mk(cx),
            right: mk(cx),
            scroll: ScrollHandle::new(),
        }
    }
}

/// Local-history state (issue #7): the persisted config, the open project's snapshot
/// store (shared with background record tasks), the save-burst flush state, and the
/// Local History window (timeline + snapshot ↔ current aligned panes — the compare
/// pattern). See `views/local_history.rs` for all the logic.
struct LocalHistoryView {
    /// Persisted settings (enabled / retention / throttle — `history.json`).
    cfg: kyde_config::history::HistoryCfg,
    /// The open project's snapshot store. `None` = disabled or no project. Shared with
    /// background record tasks (all disk writes happen off the UI thread).
    store: Option<std::sync::Arc<std::sync::Mutex<kyde_local_history::Store>>>,
    /// The project `store` belongs to — a mismatch with `repo_root` triggers a re-open.
    store_root: Option<PathBuf>,
    /// Paths saved since the last flush; snapshotted together when the throttle fires.
    pending: std::collections::HashSet<PathBuf>,
    /// Whether a throttle flush timer is already armed.
    flush_scheduled: bool,
    /// An external-change scan is running (`lh_scan_external`) — scans never overlap.
    scanning: bool,
    /// A refresh asked for a scan while one ran; it runs again when that one finishes.
    rescan: bool,
    /// The file the Local History window is showing.
    path: Option<PathBuf>,
    /// Its timeline, newest first.
    events: Vec<kyde_local_history::Event>,
    /// Selected timeline row.
    selected: usize,
    /// Files changed at or since the selected snapshot (distinct paths of
    /// `events[0..=selected]` still differing from their state at it, sorted) — the
    /// bottom "changed files" panel. Every listed file has a working revert.
    files: Vec<PathBuf>,
    /// `files` as a tree (folders + files, the Browse-tree model).
    files_tree: tree::Tree,
    /// Expanded dirs in the changed-files panel (reset to all-expanded on recompute).
    files_expanded: std::collections::HashSet<PathBuf>,
    /// The changed-files panel's selection — the file the diff panes + restores target.
    /// `None` falls back to the selected event's own file.
    file_selected: Option<PathBuf>,
    /// The targeted file is missing from disk (deleted since the snapshot) — the
    /// header says "Deleted" instead of an empty "Current" pane.
    current_missing: bool,
    /// Snapshot (old) → current (new) diff for the selected row.
    diff: Option<FileDiff>,
    /// Left pane — the snapshot (read-only).
    left: Entity<CodeEditor>,
    /// Right pane — the current file (read-only; restores write the file and re-diff).
    right: Entity<CodeEditor>,
    /// Shared scroll for both panes + the gutter.
    scroll: ScrollHandle,
}

impl LocalHistoryView {
    fn new(cx: &mut Context<Kyde>) -> Self {
        let mk = |cx: &mut Context<Kyde>| {
            cx.new(|cx| {
                let mut e = CodeEditor::read_only(cx, String::new(), Lang::PlainText);
                e.line_numbers = true;
                e
            })
        };
        Self {
            cfg: kyde_config::history::HistoryCfg::load(),
            store: None,
            store_root: None,
            pending: std::collections::HashSet::new(),
            flush_scheduled: false,
            scanning: false,
            rescan: false,
            path: None,
            events: Vec::new(),
            selected: 0,
            files: Vec::new(),
            files_tree: tree::Tree::default(),
            files_expanded: std::collections::HashSet::new(),
            file_selected: None,
            current_missing: false,
            diff: None,
            left: mk(cx),
            right: mk(cx),
            scroll: ScrollHandle::new(),
        }
    }
}

/// Which category the Settings window's sidebar has selected. Drives `render_settings_body`'s
/// content pane.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsSection {
    Appearance,
    Keymap,
    LanguagePacks,
    LocalHistory,
    Agents,
}

impl SettingsSection {
    /// Sidebar order + labels.
    pub(crate) const ALL: &'static [(SettingsSection, &'static str)] = &[
        (SettingsSection::Appearance, "Appearance"),
        (SettingsSection::Keymap, "Keymap"),
        (SettingsSection::LanguagePacks, "Language Packs"),
        (SettingsSection::LocalHistory, "Local History"),
        (SettingsSection::Agents, "Agents"),
    ];
}

/// A separate native OS window hosting one of Kyde's modals (Rollback / Push / …). It holds
/// the `Kyde` entity, observes it (so checkbox/refresh changes repaint), and builds its body
/// by delegating into `Kyde` — `kyde.update(..)` is safe here because the window is opened
/// from a spawned task (never during a `Kyde` update), so there's no re-entrant lease.
struct ModalWindow {
    kyde: Entity<Kyde>,
    kind: ModalKind,
    focus: FocusHandle,
    /// The window's title, for the title strip it draws under client-side decorations.
    title: SharedString,
    /// A press on that strip a drag would move the window from (see `chrome::drag_area`).
    drag_armed: std::rc::Rc<std::cell::Cell<bool>>,
}

impl ModalWindow {
    fn new(
        kyde: Entity<Kyde>,
        kind: ModalKind,
        title: SharedString,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&kyde, |_, _, cx| cx.notify()).detach();
        // A find bar hosted here goes with the window (it would otherwise linger "open"
        // with nowhere to render, eating the main window's Escape).
        let host_of = kyde.clone();
        cx.on_release(move |_, cx| {
            host_of.update(cx, |k, kcx| {
                k.find_host_closed(FindHost::Modal(kind), kcx);
                // Closing Settings mid-record must not leave the keystroke capture running.
                if kind == ModalKind::Settings {
                    k.stop_key_recording();
                }
            });
        })
        .detach();
        Self {
            kyde,
            kind,
            focus: cx.focus_handle(),
            title,
            drag_armed: std::rc::Rc::default(),
        }
    }
}

impl Focusable for ModalWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ModalWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Its title bar matches the theme, light or dark, like the main window's.
        #[cfg(target_os = "macos")]
        platform::glass::set_window_dark(window, chrome::theme_dark());
        let kyde = self.kyde.clone();
        let kind = self.kind;
        // A context menu opened in this window takes the keyboard (issue #81).
        kyde.update(cx, |k, kcx| {
            k.focus_menu_if_pending(Some(kind), window, kcx);
        });
        let body = kyde.update(cx, |k, kcx| match kind {
            ModalKind::Rollback => k.render_rollback_body(kcx),
            ModalKind::Push => k.render_push_body(kcx),
            ModalKind::NewBranch => k.render_new_branch_body(kcx),
            ModalKind::Plugins => k.render_plugins_body(kcx),
            ModalKind::Fonts => k.render_fonts_body(kcx),
            ModalKind::ClearData => k.render_clear_data_body(kcx),
            ModalKind::Settings => k.render_settings_body(kcx),
            ModalKind::Merge => k.render_merge_body(kcx),
            ModalKind::Compare => k.render_compare_body(kcx),
            ModalKind::LocalHistory => k.render_local_history_body(kcx),
            ModalKind::ClearLocalHistory => k.render_clear_local_history_body(kcx),
            ModalKind::ConfirmGitInit => k.render_confirm_git_init_body(kcx),
            ModalKind::Changelog => k.render_changelog_body(kcx),
            ModalKind::RemoveWorktree => k.render_remove_worktree_body(kcx),
            ModalKind::Cleanup => k.render_cleanup_body(kcx),
            ModalKind::CloseTabs => k.render_close_tabs_body(kcx),
            ModalKind::Scrollback => k.render_scrollback_body(kcx),
            ModalKind::OwnUse => k.render_own_use_body(kcx),
        });
        // ⌘F over a pane here: the body floats the find bar over its panes (`find_bar`).
        let host = FindHost::Modal(kind);
        // Drawing its own decorations (Wayland), the window gets a title strip with a close
        // button, and resize handles along its edges (see `chrome`).
        let client = chrome::client_decorations(window);
        let body = match client {
            Some(_) => div()
                .size_full()
                .flex()
                .flex_col()
                .child(chrome::modal_title_strip(
                    self.title.clone(),
                    &self.drag_armed,
                ))
                .child(div().flex_1().min_h_0().child(body))
                .into_any_element(),
            None => body,
        };
        div()
            .track_focus(&self.focus)
            .key_context("Modal")
            .size_full()
            // ⌘F / ⌘R / ⌘G & co. resolve against this window's panes. The handlers are
            // `Kyde`'s; the bar's own Escape/Enter fire from its "FindBar" key context
            // (dispatched before `on_key_down`, so Escape closes the bar, not the window).
            .on_action(cx.listener(move |this, _: &FindInFile, w, cx| {
                this.kyde
                    .update(cx, |k, kcx| k.open_find(host, false, w, kcx));
            }))
            .on_action(cx.listener(move |this, _: &ReplaceInFile, w, cx| {
                this.kyde
                    .update(cx, |k, kcx| k.open_find(host, true, w, kcx));
            }))
            .on_action(cx.listener(|this, a: &FindNext, w, cx| {
                this.kyde.update(cx, |k, kcx| k.find_next(a, w, kcx));
            }))
            .on_action(cx.listener(|this, a: &FindPrev, w, cx| {
                this.kyde.update(cx, |k, kcx| k.find_prev(a, w, kcx));
            }))
            .on_action(cx.listener(|this, a: &CloseFind, w, cx| {
                this.kyde.update(cx, |k, kcx| k.close_find(a, w, kcx));
            }))
            .on_action(cx.listener(|this, a: &ReplaceOne, w, cx| {
                this.kyde.update(cx, |k, kcx| k.replace_one(a, w, kcx));
            }))
            .on_action(cx.listener(|this, a: &ReplaceAll, w, cx| {
                this.kyde.update(cx, |k, kcx| k.replace_all(a, w, kcx));
            }))
            .on_action(cx.listener(|this, a: &FindSwitchField, w, cx| {
                this.kyde
                    .update(cx, |k, kcx| k.find_switch_field(a, w, kcx));
            }))
            .bg(theme::get().panel_bg)
            .text_color(theme::get().text)
            .font_family(theme::font::ui_family())
            .text_size(px(theme::get().ui_font_size))
            // Escape closes (cancels) the window; Enter triggers a confirm-style dialog's
            // primary action, IDE default-button style (see `Kyde::modal_confirm`).
            .on_key_down(
                cx.listener(move |this, ev: &gpui::KeyDownEvent, window, cx| {
                    match ev.keystroke.key.as_str() {
                        "escape" => window.remove_window(),
                        "enter" => this.kyde.update(cx, |k, kcx| k.modal_confirm(kind, kcx)),
                        _ => {}
                    }
                }),
            )
            .child(body)
            .when(client.is_some(), |d| {
                d.relative().children(chrome::resize_handles(client))
            })
    }
}

/// Make a user-typed branch name git-safe (`git check-ref-format` rules), so typing a commit
/// subject like `fix: thing here` yields the valid `fix-thing-here` instead of being rejected.
/// Whitespace and every character git forbids in a ref (`~ ^ : ? * [ \` + control chars)
/// become single hyphens (runs collapsed); the `@{` and `..` sequences are removed; and
/// leading/trailing `/ . -` plus a trailing `.lock` are trimmed. Internal `/` is preserved so
/// namespaced names (`feat/x`) still work.
fn slugify_branch(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut prev_dash = false;
    for ch in name.trim().chars() {
        let forbidden = ch.is_whitespace()
            || matches!(ch, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
            || (ch as u32) < 0x20
            || ch == '\x7f';
        if forbidden {
            // Collapse any run of forbidden chars to one hyphen.
            if !prev_dash {
                out.push('-');
                prev_dash = true;
            }
        } else {
            out.push(ch);
            prev_dash = false;
        }
    }
    // git also forbids the `@{` and `..` sequences anywhere in a ref, and `//`.
    out = out.replace("@{", "-");
    while out.contains("..") {
        out = out.replace("..", ".");
    }
    while out.contains("//") {
        out = out.replace("//", "/");
    }
    // No leading/trailing `/ . -`; strip a trailing `.lock` (also disallowed).
    let mut s = out.trim_matches(['/', '.', '-']).to_string();
    if let Some(stripped) = s.strip_suffix(".lock") {
        s = stripped.trim_end_matches(['/', '.', '-']).to_string();
    }
    s
}

fn status_color(s: FileStatus) -> kyde_color::Color {
    match s {
        FileStatus::Added => theme::get().status_added,
        FileStatus::Modified | FileStatus::Renamed => theme::get().status_modified,
        FileStatus::Deleted => theme::get().status_deleted,
        FileStatus::Untracked => theme::get().status_untracked,
        FileStatus::Conflict => theme::get().status_conflict,
    }
}

impl Focusable for Kyde {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// A flattened row of the branch tree.
struct BranchRow {
    label: String,
    depth: usize,
    node: BranchNode,
}
enum BranchNode {
    /// A section root ("Recent"/"Local") or a `/`-segment folder.
    Folder {
        key: String,
        expanded: bool,
        section: bool,
    },
    /// A checkout-able branch; `full` is the complete ref name.
    Leaf { full: String },
}

/// Build the branch tree: "Recent" + "Local" sections as roots, with `/` in branch
/// names forming nested folders. `force_open` (search active) reveals everything.
fn branch_rows(
    recent: &[String],
    all: &[String],
    remotes: &[String],
    expanded: &std::collections::HashSet<String>,
    force_open: bool,
) -> Vec<BranchRow> {
    let mut rows = Vec::new();
    for (label, key, list) in [
        ("Recent", "sec:recent", recent),
        ("Local", "sec:local", all),
        ("Remote", "sec:remote", remotes),
    ] {
        if list.is_empty() {
            continue;
        }
        let open = force_open || expanded.contains(key);
        rows.push(BranchRow {
            label: label.into(),
            depth: 0,
            node: BranchNode::Folder {
                key: key.into(),
                expanded: open,
                section: true,
            },
        });
        if open {
            let items: Vec<(String, String)> =
                list.iter().map(|b| (b.clone(), b.clone())).collect();
            emit_branch_level(&mut rows, items, key, 1, expanded, force_open);
        }
    }
    rows
}

/// Recursively emit one level: `items` are (remaining-suffix, full-name) pairs.
fn emit_branch_level(
    rows: &mut Vec<BranchRow>,
    items: Vec<(String, String)>,
    key_prefix: &str,
    depth: usize,
    expanded: &std::collections::HashSet<String>,
    force_open: bool,
) {
    use std::collections::BTreeMap;
    let mut folders: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut leaves: Vec<(String, String)> = Vec::new();
    for (suffix, full) in items {
        match suffix.split_once('/') {
            Some((head, rest)) => folders
                .entry(head.to_string())
                .or_default()
                .push((rest.to_string(), full)),
            None => leaves.push((suffix, full)),
        }
    }
    // Folders first (sorted by BTreeMap), then leaves.
    for (seg, kids) in folders {
        let key = format!("{key_prefix}/{seg}");
        let open = force_open || expanded.contains(&key);
        rows.push(BranchRow {
            label: seg,
            depth,
            node: BranchNode::Folder {
                key: key.clone(),
                expanded: open,
                section: false,
            },
        });
        if open {
            emit_branch_level(rows, kids, &key, depth + 1, expanded, force_open);
        }
    }
    leaves.sort_by_key(|a| a.0.to_lowercase());
    for (suffix, full) in leaves {
        rows.push(BranchRow {
            label: suffix,
            depth,
            node: BranchNode::Leaf { full },
        });
    }
}

/// Raster image types we preview inline (rendered with `img()` instead of the
/// text editor). SVG stays a text/icon file — it has its own vector path.
fn is_image(path: &std::path::Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "avif" | "tiff" | "tif"
    )
}

/// Font files preview in their own typeface (gated by the "font" plugin) rather than loading
/// binary bytes into the text editor.
fn is_font_file(path: &std::path::Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "ttf" | "otf" | "ttc" | "otc"
    )
}

/// Extract a font's display family name from its bytes (Typographic Family, id 16, preferred;
/// else Family, id 1) so the preview can register + render it. `None` if it won't parse.
fn font_family_name(bytes: &[u8]) -> Option<String> {
    let face = ttf_parser::Face::parse(bytes, 0).ok()?;
    let mut fallback = None;
    for name in face.names() {
        match name.name_id {
            16 => {
                if let Some(s) = name.to_string() {
                    return Some(s);
                }
            }
            1 if fallback.is_none() => fallback = name.to_string(),
            _ => {}
        }
    }
    fallback
}

/// Sentinel path for the virtual "Scratches" tree folder. The leading control char keeps
/// it from ever matching a real file path (used only for tree grouping + expand state).
fn scratch_group_path() -> PathBuf {
    PathBuf::from("\u{1}Scratches")
}

// The Kyde config directory (`~/.config/kyde`, XDG-respecting) holds every persisted file:
// plugins.json, keymap.json, theme.json, projects.json, ui.json. Removing it is the full
// "clear data" reset (uninstalls all plugins + drops all cached settings).
use kyde_config::store::config_dir;

/// Tiny persisted UI prefs (`~/.config/kyde/ui.json`), e.g. the FPS-monitor toggle.
fn ui_settings_path() -> PathBuf {
    kyde_config::store::config_path("ui.json")
}
/// Read one boolean key from `ui.json` (missing file/key → `default`).
fn load_ui_bool(key: &str, default: bool) -> bool {
    std::fs::read_to_string(ui_settings_path())
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get(key).and_then(serde_json::Value::as_bool))
        .unwrap_or(default)
}
/// Set one boolean key in `ui.json`, preserving the file's other keys (read-modify-write so
/// e.g. saving the terminal pref never clobbers `show_fps`).
fn save_ui_bool(key: &str, val: bool) {
    let p = ui_settings_path();
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut v = std::fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(obj) = v.as_object_mut() {
        obj.insert(key.to_string(), serde_json::Value::Bool(val));
    }
    let _ = std::fs::write(&p, v.to_string());
}
fn load_show_fps() -> bool {
    load_ui_bool("show_fps", false)
}
fn save_show_fps(v: bool) {
    save_ui_bool("show_fps", v);
}

/// One visual row of the aligned side-by-side diff. `old`/`new` index into each
/// side's lines (`None` = filler/blank).
struct DiffRow {
    old: Option<usize>,
    new: Option<usize>,
}

/// Flatten a `FileDiff` into aligned rows. Equal regions advance both sides
/// together; each hunk pairs its old/new lines and pads the shorter side so the
/// two panes stay vertically in sync (and the center gutter lines up).
fn aligned_rows(d: &FileDiff) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    let (mut o, mut n) = (0usize, 0usize);
    for h in &d.hunks {
        while o < h.old_range.start && n < h.new_range.start {
            rows.push(DiffRow {
                old: Some(o),
                new: Some(n),
            });
            o += 1;
            n += 1;
        }
        let (ol, nl) = (h.old_range.len(), h.new_range.len());
        for i in 0..ol.max(nl) {
            rows.push(DiffRow {
                old: (i < ol).then(|| h.old_range.start + i),
                new: (i < nl).then(|| h.new_range.start + i),
            });
        }
        o = h.old_range.end;
        n = h.new_range.end;
    }
    while o < d.old.len() && n < d.new.len() {
        rows.push(DiffRow {
            old: Some(o),
            new: Some(n),
        });
        o += 1;
        n += 1;
    }
    rows
}

/// The aligned layout's shape without materialising its rows: `(total rows, (row, hunk) of
/// each hunk's first row)`. O(hunks), where [`aligned_rows`] is O(lines) — the render
/// paths only need where the gutter controls go, every frame.
fn hunk_starts(d: &FileDiff) -> (usize, Vec<(usize, usize)>) {
    let (mut o, mut n, mut row) = (0usize, 0usize, 0usize);
    let mut starts = Vec::with_capacity(d.hunks.len());
    for (hi, h) in d.hunks.iter().enumerate() {
        // The equal stretch before the hunk advances both sides together.
        row += h
            .old_range
            .start
            .saturating_sub(o)
            .min(h.new_range.start.saturating_sub(n));
        starts.push((row, hi));
        row += h.old_range.len().max(h.new_range.len());
        o = h.old_range.end;
        n = h.new_range.end;
    }
    row += d
        .old
        .len()
        .saturating_sub(o)
        .min(d.new.len().saturating_sub(n));
    (row, starts)
}

/// Filler (blank alignment rows) for the two diff panes. `(left_map, left_end, right_map,
/// right_end)` — `map[b] = N` blank rows before buffer line `b`; `end` = trailing blanks.
/// Computed from the aligned rows so both panes end up the same number of display rows.
fn diff_fillers(
    d: &FileDiff,
) -> (
    std::collections::HashMap<usize, usize>,
    usize,
    std::collections::HashMap<usize, usize>,
    usize,
) {
    let (mut left, mut right) = (
        std::collections::HashMap::new(),
        std::collections::HashMap::new(),
    );
    let (mut lblank, mut rblank) = (0usize, 0usize);
    for r in aligned_rows(d) {
        match r.old {
            Some(o) => {
                if lblank > 0 {
                    left.insert(o, lblank);
                    lblank = 0;
                }
            }
            None => lblank += 1,
        }
        match r.new {
            Some(n) => {
                if rblank > 0 {
                    right.insert(n, rblank);
                    rblank = 0;
                }
            }
            None => rblank += 1,
        }
    }
    (left, lblank, right, rblank)
}

/// Per-line hunk backgrounds for the two diff panes: `(old_side, new_side)`,
/// keyed by buffer line index.
fn diff_line_bgs(
    d: &FileDiff,
) -> (
    std::collections::HashMap<usize, kyde_color::Color>,
    std::collections::HashMap<usize, kyde_color::Color>,
) {
    let t = theme::get();
    let (mut old, mut new) = (
        std::collections::HashMap::new(),
        std::collections::HashMap::new(),
    );
    for h in &d.hunks {
        match h.kind {
            HunkKind::Deleted => {
                for l in h.old_range.clone() {
                    old.insert(l, t.diff_deleted_bg);
                }
            }
            HunkKind::Added => {
                for l in h.new_range.clone() {
                    new.insert(l, t.diff_inserted_bg);
                }
            }
            HunkKind::Modified => {
                for l in h.old_range.clone() {
                    old.insert(l, t.diff_modified_bg);
                }
                for l in h.new_range.clone() {
                    new.insert(l, t.diff_modified_bg);
                }
            }
        }
    }
    (old, new)
}

/// Buffer line index → byte ranges within that line that changed (one diff side).
type LineWordBgs = std::collections::HashMap<usize, Vec<std::ops::Range<usize>>>;

/// Per-line word-level highlight ranges for the two diff panes: `(old_side, new_side)`,
/// keyed by buffer line index → byte ranges within that line that actually changed.
fn diff_word_bgs(d: &FileDiff) -> (LineWordBgs, LineWordBgs) {
    let (mut old, mut new) = (
        std::collections::HashMap::new(),
        std::collections::HashMap::new(),
    );
    for h in &d.hunks {
        for (line, range) in &h.old_word_ranges {
            old.entry(*line)
                .or_insert_with(Vec::new)
                .push(range.clone());
        }
        for (line, range) in &h.new_word_ranges {
            new.entry(*line)
                .or_insert_with(Vec::new)
                .push(range.clone());
        }
    }
    (old, new)
}

/// Turn "cmd-shift-o" into "⌘⇧O" for display ("Ctrl+Shift+O" off macOS).
fn pretty_key(k: &str) -> String {
    key_parts(k).join(if cfg!(target_os = "macos") { "" } else { "+" })
}

/// "cmd-shift-o" → `["⌘", "⇧", "O"]`: one glyph per key, for key-cap rendering. Off macOS the
/// modifiers are words, and `cmd` is Ctrl as `keymap::platform_key` binds it:
/// `["Ctrl", "Shift", "O"]`.
fn key_parts(k: &str) -> Vec<String> {
    if cfg!(target_os = "macos") {
        key_glyphs(k)
    } else {
        key_words(k)
    }
}

/// [`key_parts`] off macOS: `Ctrl` / `Alt` / `Shift` / `Super` and named keys as words
/// (arrows stay arrows).
fn key_words(k: &str) -> Vec<String> {
    let (mods, key) = match k.strip_suffix("--") {
        Some(mods) => (mods, "-"),
        None => k.rsplit_once('-').unwrap_or(("", k)),
    };
    let word = |part: &str| match part {
        "cmd" | "ctrl" | "secondary" => "Ctrl".to_string(),
        "alt" | "opt" => "Alt".to_string(),
        "shift" => "Shift".to_string(),
        "super" | "win" => "Super".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "escape" => "Esc".to_string(),
        // "f3" → "F3", "enter" → "Enter", "pageup" → "Pageup", "o" → "O".
        other => {
            let mut chars = other.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        }
    };
    let mut parts: Vec<String> = Vec::new();
    for m in mods.split('-').filter(|m| !m.is_empty()) {
        let w = word(m);
        // `cmd-ctrl-x` is one Ctrl off macOS.
        if !parts.contains(&w) {
            parts.push(w);
        }
    }
    parts.push(word(key));
    parts
}

/// [`key_parts`] on macOS: the menu-bar glyphs.
fn key_glyphs(k: &str) -> Vec<String> {
    // The key itself may be `-` (`cmd--`): split it off before the modifiers.
    let (mods, key) = match k.strip_suffix("--") {
        Some(mods) => (mods, "-"),
        None => k.rsplit_once('-').unwrap_or(("", k)),
    };
    let glyph = |part: &str| match part {
        "cmd" => "⌘".to_string(),
        "shift" => "⇧".to_string(),
        "ctrl" => "⌃".to_string(),
        "alt" | "opt" => "⌥".to_string(),
        "enter" => "⏎".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "backspace" => "⌫".to_string(),
        "tab" => "⇥".to_string(),
        "space" => "Space".to_string(),
        other => other.to_uppercase(),
    };
    mods.split('-')
        .filter(|m| !m.is_empty())
        .chain(std::iter::once(key))
        .map(glyph)
        .collect()
}

/// Embedded asset source for `svg()` icons (Lucide, MIT). Paths are relative, e.g.
/// `"icons/folder.svg"`.
struct Assets;

impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        let bytes: &'static [u8] = match path {
            "icons/folder.svg" => include_bytes!("../assets/icons/folder.svg"),
            // Agents sidebar: New group.
            "icons/folder-plus.svg" => include_bytes!("../assets/icons/folder-plus.svg"),
            "icons/git-branch.svg" => include_bytes!("../assets/icons/git-branch.svg"),
            // Agents sidebar: a worktree whose pull request is merged.
            "icons/git-merge.svg" => include_bytes!("../assets/icons/git-merge.svg"),
            "icons/history.svg" => include_bytes!("../assets/icons/history.svg"),
            "icons/layers.svg" => include_bytes!("../assets/icons/layers.svg"),
            #[cfg(feature = "terminal")]
            "icons/terminal.svg" => include_bytes!("../assets/icons/terminal.svg"),
            // Agents view (rail icon, add-space, clean-up-idle-tabs).
            "icons/bot.svg" => include_bytes!("../assets/icons/bot.svg"),
            "icons/gauge.svg" => include_bytes!("../assets/icons/gauge.svg"),
            "icons/eraser.svg" => include_bytes!("../assets/icons/eraser.svg"),
            "icons/list-checks.svg" => include_bytes!("../assets/icons/list-checks.svg"),
            // Its window's rows: a review to start / comments to action.
            "icons/eye.svg" => include_bytes!("../assets/icons/eye.svg"),
            "icons/message-square.svg" => include_bytes!("../assets/icons/message-square.svg"),
            "icons/pin.svg" => include_bytes!("../assets/icons/pin.svg"),
            "icons/pin-off.svg" => include_bytes!("../assets/icons/pin-off.svg"),
            "icons/info.svg" => include_bytes!("../assets/icons/info.svg"),
            "icons/plus.svg" => include_bytes!("../assets/icons/plus.svg"),
            // The Agents sidebar footer's add menu (Add Project… / New Group).
            "icons/circle-plus.svg" => include_bytes!("../assets/icons/circle-plus.svg"),
            // Its Continue Cloud Session ▸, and the mark on a tab that continues one.
            #[cfg(feature = "terminal")]
            "icons/cloud.svg" => include_bytes!("../assets/icons/cloud.svg"),
            // A project row's `…` menu: jump to its issues / pull requests / CI.
            "icons/ellipsis.svg" => include_bytes!("../assets/icons/ellipsis.svg"),
            "icons/circle-dot.svg" => include_bytes!("../assets/icons/circle-dot.svg"),
            // A worktree row's CI icon: its branch's runs passed / failed (running: circle-dot).
            "icons/circle-check.svg" => include_bytes!("../assets/icons/circle-check.svg"),
            "icons/circle-x.svg" => include_bytes!("../assets/icons/circle-x.svg"),
            "icons/git-pull-request.svg" => {
                include_bytes!("../assets/icons/git-pull-request.svg")
            }
            "icons/circle-play.svg" => include_bytes!("../assets/icons/circle-play.svg"),
            // Window chrome off macOS (see `chrome`): the menu button, and minimize / maximize
            // for a window that draws its own title bar.
            #[cfg(not(target_os = "macos"))]
            "icons/menu.svg" => include_bytes!("../assets/icons/menu.svg"),
            #[cfg(not(target_os = "macos"))]
            "icons/minus.svg" => include_bytes!("../assets/icons/minus.svg"),
            #[cfg(not(target_os = "macos"))]
            "icons/square.svg" => include_bytes!("../assets/icons/square.svg"),

            "icons/chevrons-up-down.svg" => include_bytes!("../assets/icons/chevrons-up-down.svg"),
            "icons/chevrons-down-up.svg" => include_bytes!("../assets/icons/chevrons-down-up.svg"),
            "icons/file-lines.svg" => include_bytes!("../assets/icons/file-lines.svg"),
            "icons/image.svg" => include_bytes!("../assets/icons/image.svg"),
            "icons/ban.svg" => include_bytes!("../assets/icons/ban.svg"),
            "icons/check.svg" => include_bytes!("../assets/icons/check.svg"),
            "icons/search.svg" => include_bytes!("../assets/icons/search.svg"),
            "icons/chevron-down.svg" => include_bytes!("../assets/icons/chevron-down.svg"),
            "icons/chevrons-up.svg" => include_bytes!("../assets/icons/chevrons-up.svg"),
            // Context-menu action icons.
            "icons/git-commit.svg" => include_bytes!("../assets/icons/git-commit.svg"),
            "icons/rotate-ccw.svg" => include_bytes!("../assets/icons/rotate-ccw.svg"),
            "icons/arrow-down-to-line.svg" => {
                include_bytes!("../assets/icons/arrow-down-to-line.svg")
            }
            "icons/arrow-down.svg" => include_bytes!("../assets/icons/arrow-down.svg"),
            "icons/arrow-up.svg" => include_bytes!("../assets/icons/arrow-up.svg"),
            "icons/file-plus.svg" => include_bytes!("../assets/icons/file-plus.svg"),
            "icons/file-clock.svg" => include_bytes!("../assets/icons/file-clock.svg"),
            "icons/save.svg" => include_bytes!("../assets/icons/save.svg"),
            "icons/pencil.svg" => include_bytes!("../assets/icons/pencil.svg"),
            "icons/trash.svg" => include_bytes!("../assets/icons/trash.svg"),
            "icons/scissors.svg" => include_bytes!("../assets/icons/scissors.svg"),
            "icons/copy.svg" => include_bytes!("../assets/icons/copy.svg"),
            "icons/clipboard.svg" => include_bytes!("../assets/icons/clipboard.svg"),
            "icons/chevron-right.svg" => include_bytes!("../assets/icons/chevron-right.svg"),
            "icons/chevron-left.svg" => include_bytes!("../assets/icons/chevron-left.svg"),
            "icons/x.svg" => include_bytes!("../assets/icons/x.svg"),
            "icons/maximize-2.svg" => include_bytes!("../assets/icons/maximize-2.svg"),
            "icons/minimize-2.svg" => include_bytes!("../assets/icons/minimize-2.svg"),
            "logo.png" => include_bytes!("../assets/logo.png"),
            _ => return Ok(None),
        };
        Ok(Some(std::borrow::Cow::Borrowed(bytes)))
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(vec![
            "icons/folder.svg".into(),
            "icons/git-branch.svg".into(),
            "icons/file-lines.svg".into(),
        ])
    }
}

/// Register the bundled Inter (UI) + `JetBrains` Mono (code) faces so `font_family` resolves
/// to them instead of silently falling back to a system font. Both are OFL-licensed.
fn load_fonts(cx: &mut App) {
    let fonts: Vec<std::borrow::Cow<'static, [u8]>> = vec![
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Regular.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Medium.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Inter-SemiBold.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Bold.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-SemiBold.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Italic.ttf")),
    ];
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("kyde: failed to load bundled fonts: {e}");
    }
}

/// Path of the crash log (`~/.config/kyde/crash.log`).
fn crash_log_path() -> Option<PathBuf> {
    keymap::Keymap::config_path()
        .parent()
        .map(|d| d.join("crash.log"))
}

/// Percent-encode a string for a URL query value (RFC 3986 unreserved kept).
fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Pre-filled "New issue" URL for the kyde repo from a crash-log entry.
fn crash_issue_url(crash: &str) -> String {
    let title = crash
        .lines()
        .find(|l| !l.trim().is_empty() && !l.starts_with("==="))
        .unwrap_or("Crash report")
        .chars()
        .take(120)
        .collect::<String>();
    let trimmed: String = crash.chars().take(5000).collect();
    let body = format!(
        "**Crash report** (kyde {}, {})\n\n```\n{}\n```",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        trimmed
    );
    format!(
        "https://github.com/kyle-ssg/Kyde/issues/new?title={}&body={}",
        url_encode(&format!("Crash: {title}")),
        url_encode(&body)
    )
}

/// Append panics to `~/.config/kyde/crash.log` (with location + backtrace) and stderr,
/// so a crash leaves a trace even when launched from Finder/`gs` without a terminal.
fn install_crash_logger() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        let loc = info.location().map_or_else(
            || "unknown".into(),
            |l| format!("{}:{}:{}", l.file(), l.line(), l.column()),
        );
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(std::string::ToString::to_string)
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "<non-string panic>".into());
        let entry = format!("\n=== panic at {loc} ===\n{msg}\n{bt}\n");
        let path = keymap::Keymap::config_path()
            .parent()
            .map(|d| d.join("crash.log"));
        if let Some(path) = path {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let _ = f.write_all(entry.as_bytes());
            }
        }
        eprintln!("{entry}");
        prev(info);
    }));
}

/// macOS names an unbundled app's dock tile / menu after the **executable path's basename**.
/// The binary is `kyde` (lowercase, run via the `ky` shell function), so the dock would read
/// "kyde". macOS filesystems are case-insensitive by default, so we re-exec ourselves once via
/// the same file under the path `…/Kyde` — same binary, but now the basename is "Kyde", so the
/// dock tile reads "Kyde". No change needed to the user's shell function. The re-exec'd process
/// is already `Kyde`, so it doesn't loop; on a case-sensitive volume (no `Kyde` file) the exec
/// fails and we just continue as `kyde`. No-op off macOS.
#[cfg(target_os = "macos")]
fn reexec_with_proper_name() {
    use std::os::unix::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if exe.file_name().and_then(|s| s.to_str()) == Some("Kyde") {
        return; // already running under the capitalised name
    }
    let kyde = exe.with_file_name("Kyde");
    if kyde.exists() {
        // exec() only returns on failure — fall through and run normally as `kyde`.
        let _ = std::process::Command::new(&kyde)
            .arg0("Kyde")
            .args(std::env::args_os().skip(1))
            .exec();
    }
}

#[cfg(not(target_os = "macos"))]
fn reexec_with_proper_name() {}

/// The most recent of `recents` that's still a folder on disk — its repo's top level when it's
/// in git, else the folder itself (non-git folders open too).
fn last_project(recents: &[PathBuf]) -> Option<PathBuf> {
    recents
        .iter()
        .find(|p| p.is_dir())
        .map(|p| Repo::discover(p).map_or_else(|_| p.clone(), |repo| repo.root().to_path_buf()))
}

/// The window's app id: Linux's X11 `WM_CLASS` / Wayland `app_id`, which the dock matches
/// to the `.desktop` entry (`StartupWMClass`, see `scripts/bundle-linux.sh`) to group every
/// Kyde window under one icon. gpui ignores it on macOS.
const APP_ID: &str = "kyde";

/// Name the running process "Kyde" so the macOS dock tile / menu-bar app menu read "Kyde"
/// instead of the lowercase executable name. Must run before `NSApplication` checks in with
/// `LaunchServices`, so it's called at the very top of `main`. No-op off macOS.
#[cfg(target_os = "macos")]
fn set_app_name() {
    use objc2_foundation::{NSProcessInfo, NSString};
    NSProcessInfo::processInfo().setProcessName(&NSString::from_str("Kyde"));
}

#[cfg(not(target_os = "macos"))]
fn set_app_name() {}

/// The runtime app icon (Dock + X11 windows). Only the release workflow sets
/// `KYDE_RELEASE_BUILD`, so every local build — debug or `--release` — gets the logo upside
/// down and can't be mistaken for the installed app at a glance.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const LOGO_PNG: &[u8] = if option_env!("KYDE_RELEASE_BUILD").is_some() {
    include_bytes!("../assets/logo.png")
} else {
    include_bytes!("../assets/logo-dev.png")
};

/// Set the macOS Dock icon from the bundled logo (no `.app` bundle needed). Runs on the
/// main thread during app launch; silently no-ops if the image can't be built.
#[cfg(target_os = "macos")]
fn set_dock_icon() {
    use objc2::{AllocAnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let data = NSData::with_bytes(LOGO_PNG);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: `app` is the shared NSApplication obtained on the main thread (`mtm` proves it),
    // and `image` is a fully-initialized, objc2-retained NSImage (the `else` above bailed if
    // init failed). `setApplicationIconImage:` only reads the image and retains it itself, so
    // passing a valid `&NSImage` upholds every precondition of the AppKit call.
    unsafe { app.setApplicationIconImage(Some(&image)) };
}

#[cfg(not(target_os = "macos"))]
fn set_dock_icon() {}

/// Put Kyde's icon on its X11 windows (see `platform::window_icon`) — call after opening a
/// window. A no-op elsewhere: macOS has the Dock icon, Wayland the `.desktop` entry's.
fn set_window_icons() {
    #[cfg(target_os = "linux")]
    if gpui::guess_compositor() == "X11" {
        platform::window_icon::apply();
    }
}

/// Your approved pull request `number`, ready to squash into main (tests, screenshots).
#[cfg(feature = "terminal")]
fn approved_pr(number: u64, title: &str) -> kyde_git::github::ApprovedPr {
    kyde_git::github::ApprovedPr {
        pr: kyde_git::github::PullRequest {
            number,
            title: title.into(),
            url: format!("https://github.com/o/r/pull/{number}"),
            author: "you".into(),
            head: format!("branch-{number}"),
            draft: false,
        },
        head_oid: format!("o{number}"),
        base: "main".into(),
        into_default: true,
        checks: "SUCCESS".into(),
        method: kyde_git::github::MergeMethod::Squash,
        block: None,
    }
}

/// The `agents-cleanup` shot: the Clean Up window, with made-up approved pull requests to
/// merge — `KYDE_SHOT_REFUSED`: two more, one GitHub would refuse and one it did.
#[cfg(feature = "terminal")]
fn shot_cleanup(view: &mut Kyde, cx: &mut Context<Kyde>) {
    // Taken for being read already, so nothing asks GitHub over the made-up ones.
    view.agents.approved.checking = true;
    view.agents_cleanup_now(cx);
    let pr = approved_pr;
    let mut found = vec![
        pr(301, "Find: whole-word toggle"),
        pr(304, "Resume a worktree's sessions on open"),
        kyde_git::github::ApprovedPr {
            checks: "FAILURE".into(),
            ..pr(309, "Retry a dropped review")
        },
    ];
    let refused = std::env::var_os("KYDE_SHOT_REFUSED").is_some();
    if refused {
        found.push(kyde_git::github::ApprovedPr {
            block: Some("This branch has conflicts that must be resolved"),
            ..pr(312, "Fold the bulk window by project")
        });
        found.push(pr(315, "Name the open PR a worktree waits on"));
    }
    let space = view.agents.cfg.spaces[0].path.clone();
    view.agents_set_approved(vec![(space, Ok(found))], cx);
    if let (true, Some(r)) = (refused, view.agents.approved.rows.last_mut()) {
        r.ticked = Some(false);
        r.merge = MergeStep::Refused("Head branch was modified".into());
    }
}

/// Drive `Kyde` into one named screenshot state. Called only when `KYDE_SHOT` is set
/// (see the call site in `main`). Each arm assumes the open project is this repo and sets
/// the exact plugin install set it needs so highlighting / the install banner are
/// deterministic regardless of any pre-existing config.
fn apply_shot(view: &mut Kyde, name: &str, window: &mut Window, cx: &mut Context<Kyde>) {
    // Screenshots hide the visible FPS counter — only the dedicated `fps` shot turns it on, in
    // its own arm.
    // Force the install list to exactly `on` (everything else uninstalled), then persist.
    let set_packs = |view: &mut Kyde, on: &[&str]| {
        for id in ["rust", "json", "markdown", "typescript", "javascript"] {
            if on.contains(&id) {
                view.plugins.install(id);
            } else {
                view.plugins.uninstall(id);
            }
        }
        view.plugins.save();
    };
    // Pick the changed file to open in the diff pane: prefer the curated `color.rs` showcase
    // (the screenshot fixture edits it), then any Rust file, else the first change.
    fn diff_pick(view: &Kyde) -> Option<usize> {
        view.files
            .iter()
            .position(|f| f.path.ends_with("color.rs"))
            .or_else(|| {
                view.files
                    .iter()
                    .position(|f| f.path.extension().and_then(|e| e.to_str()) == Some("rs"))
            })
            .or(if view.files.is_empty() { None } else { Some(0) })
    }
    match name {
        // Commit view, a changed Rust file selected → side-by-side coloured diff.
        "git-diff" => {
            set_packs(view, &["rust"]);
            // The live repo may be clean (nothing to diff). screenshots.sh seeds a tiny
            // fixture repo with a guaranteed working-tree change and passes its path here,
            // so the diff pane always has content to show.
            if let Ok(repo) = std::env::var("KYDE_SHOT_REPO") {
                view.open_project(PathBuf::from(repo), cx);
                // Only the fixture's tab: the repo Kyde was launched on would read as a second
                // "kyde" project.
                let root = view.repo_root.clone();
                view.open_projects.retain(|p| Some(p) == root.as_ref());
            }
            view.enter_commit(cx);
            // Click a changed file so the main content shows a side-by-side diff.
            if let Some(i) = diff_pick(view) {
                view.select_with(i, Some(cx));
            }
        }
        // Same side-by-side diff as `git-diff`, but with the "Kyde Light" palette applied first
        // so the README can show the light theme. Switches the live theme before any render.
        "light" => {
            // Ephemeral (no save): the shots share one throwaway config dir, so persisting the
            // light palette here would make every later (dark) shot launch in light mode.
            theme::set_palette_ephemeral(theme::Theme::light());
            set_packs(view, &["rust"]);
            if let Ok(repo) = std::env::var("KYDE_SHOT_REPO") {
                view.open_project(PathBuf::from(repo), cx);
            }
            view.enter_commit(cx);
            let pick = view
                .files
                .iter()
                .position(|f| f.path.as_path() == std::path::Path::new("README.md"))
                .or(if view.files.is_empty() { None } else { Some(0) });
            if let Some(i) = pick {
                view.select_with(i, Some(cx));
            }
        }
        // Browse a Rust file with the pack uninstalled → "Install Rust support?" banner.
        "plugins" => {
            set_packs(view, &[]);
            view.open_file(PathBuf::from("src/main.rs"), cx);
        }
        // The Language Plugins native modal window (lists every language pack with toggles).
        // A few installed so both on/off states show.
        "plugins-window" => {
            set_packs(view, &["rust", "json", "markdown", "typescript"]);
            view.act_open_plugins(&OpenPlugins, window, cx);
        }
        // Browse a Markdown file with the pack installed → live rendered preview pane.
        "markdown-support" => {
            set_packs(view, &["markdown"]);
            view.open_file(PathBuf::from("README.md"), cx);
        }
        // Go to File (Cmd+Shift+O): the fuzzy file finder open over a file, with a query
        // typed so matched files are listed. Setting the query fires the editor's Changed
        // event → recompute_finder runs the fuzzy match.
        "go-to-file" => {
            set_packs(view, &["rust"]);
            view.open_file(PathBuf::from("src/main.rs"), cx);
            view.act_go_to_file(&GoToFile, window, cx);
            view.finder.query.update(cx, |e, cx| {
                e.set_content("render".to_string(), Lang::PlainText, cx);
            });
            cx.notify();
        }
        // Find in Files (Cmd+Shift+F): the content-search finder open over a file, with the
        // query "kyde" typed in so `git grep` results are showing. Setting the query content
        // fires the editor's Changed event → recompute_finder runs the grep.
        "find-in-files" => {
            set_packs(view, &["rust"]);
            view.open_file(PathBuf::from("src/main.rs"), cx);
            view.act_find_in_files(&FindInFiles, window, cx);
            view.finder.query.update(cx, |e, cx| {
                e.set_content("kyde".to_string(), Lang::PlainText, cx);
            });
            cx.notify();
        }
        // Commit view (diff behind) + the Rollback native modal window open over it.
        // Rollback window over the Commit view. screenshots.sh passes the git-diff fixture
        // (KYDE_SHOT_REPO, guaranteed working-tree changes): on a clean repo there's nothing
        // to roll back, the window never opens, and the capture waits on a bare Commit view.
        "rollback" => {
            set_packs(view, &["rust"]);
            if let Ok(repo) = std::env::var("KYDE_SHOT_REPO") {
                view.open_project(PathBuf::from(repo), cx);
            }
            view.enter_commit(cx);
            view.open_rollback_path(PathBuf::new(), cx);
        }
        // Browse a large file with the FPS monitor on, scrolled partway down.
        "fps" => {
            set_packs(view, &["json"]);
            view.fps.show = true;
            if let Ok(f) = std::env::var("KYDE_SHOT_FILE") {
                view.open_file(PathBuf::from(f), cx);
            }
            // Negative Y offset = scrolled down into the file.
            view.browse
                .editor_scroll
                .set_offset(gpui::point(px(0.0), px(-600.0 * editor::line_height_px())));
            cx.notify();
        }
        // Browse an invalid JSON file (KYDE_SHOT_FILE) with the JSON pack installed →
        // wavy red squiggles under the parse errors (error highlighting is on by
        // default for installed packs).
        "error-highlight" => {
            set_packs(view, &["json"]);
            if let Ok(f) = std::env::var("KYDE_SHOT_FILE") {
                view.open_file(PathBuf::from(f), cx);
            }
        }
        // Browse an image (KYDE_SHOT_FILE): the whole picture, scaled to fit the pane —
        // or, with KYDE_SHOT_ZOOM (points per image pixel), zoomed in on its top-left.
        "image" => {
            if let Ok(f) = std::env::var("KYDE_SHOT_FILE") {
                let f = PathBuf::from(f);
                view.open_file(f.clone(), cx);
                let zoom = std::env::var("KYDE_SHOT_ZOOM").ok();
                if let Some(zoom) = zoom.and_then(|z| z.parse().ok()) {
                    let abs = view.repo_root.as_ref().map_or(f.clone(), |r| r.join(&f));
                    view.browse.image_zoom.preset(abs, zoom);
                }
            }
        }
        // Browse a JSON file (KYDE_SHOT_FILE) with a multi-line selection and the editor
        // context menu open → the Sort Lines / Sort Object Keys items above the git commands.
        "sort-menu" => {
            set_packs(view, &["json"]);
            if let Ok(f) = std::env::var("KYDE_SHOT_FILE") {
                view.open_file(PathBuf::from(f), cx);
            }
            view.browse
                .editor
                .update(cx, |e, cx| e.select_range(2..30, cx));
            if let Some(p) = view.browse.open_path.clone() {
                view.open_menu(
                    gpui::point(px(560.0), px(200.0)),
                    MenuTarget::EditorGit(p, true, true, true),
                    cx,
                );
            }
        }
        // The Local History window for KYDE_SHOT_FILE: seeds two snapshots (so the
        // timeline + snapshot ↔ current diff populate), then opens the window.
        "local-history" => {
            set_packs(view, &["json"]);
            if let Ok(f) = std::env::var("KYDE_SHOT_FILE") {
                let rel = PathBuf::from(f);
                // Open the store synchronously — the async `lh_sync_store` open would
                // race the shot's seeding below.
                if let Some(root) = view.repo_root.clone() {
                    if let Ok(s) = kyde_local_history::Store::for_project(&root) {
                        view.lh.store_root = Some(root);
                        view.lh.store = Some(std::sync::Arc::new(std::sync::Mutex::new(s)));
                    }
                }
                if let (Some(store), Some(root)) = (view.lh.store.clone(), view.repo_root.clone()) {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
                    let current = git::read_file_text(root.join(&rel)).unwrap_or_default();
                    if let Ok(mut s) = store.lock() {
                        let _ = s.record(
                            &rel,
                            &format!("{current}\n\"an: \\\"older\\\" revision\"\n"),
                            kyde_local_history::EventKind::Change,
                            None,
                            now.saturating_sub(3_600_000),
                        );
                        let _ = s.record(
                            &rel,
                            &current,
                            kyde_local_history::EventKind::Label,
                            Some("Before rollback".into()),
                            now.saturating_sub(600_000),
                        );
                    }
                }
                view.open_local_history(rel, cx);
                // Select the newest change (row 0): under Model B its "before" side is the
                // older snapshot, so the panes show a real before→current diff with hunks.
                view.lh_select(0, cx);
            }
        }
        // The Compare window over two fixture files (KYDE_SHOT_FILE ↔ KYDE_SHOT_FILE_B):
        // side-by-side aligned panes + the center apply gutter.
        "compare" => {
            set_packs(view, &["json"]);
            if let (Ok(a), Ok(b)) = (
                std::env::var("KYDE_SHOT_FILE"),
                std::env::var("KYDE_SHOT_FILE_B"),
            ) {
                view.open_compare(PathBuf::from(a), PathBuf::from(b), cx);
            }
        }
        // Find (⌘F) over a diff pane (issue #86): `find-diff` = the commit view's working
        // pane, `find-compare` = the Compare window over KYDE_SHOT_FILE ↔ KYDE_SHOT_FILE_B.
        // KYDE_SHOT_QUERY sets the search (default "fn").
        "find-diff" | "find-compare" => {
            set_packs(view, &["rust", "json"]);
            let host = if name == "find-diff" {
                if let Ok(repo) = std::env::var("KYDE_SHOT_REPO") {
                    view.open_project(PathBuf::from(repo), cx);
                }
                view.enter_commit(cx);
                if let Some(i) = diff_pick(view) {
                    view.select_with(i, Some(cx));
                }
                FindHost::Main
            } else {
                if let (Ok(a), Ok(b)) = (
                    std::env::var("KYDE_SHOT_FILE"),
                    std::env::var("KYDE_SHOT_FILE_B"),
                ) {
                    view.open_compare(PathBuf::from(a), PathBuf::from(b), cx);
                }
                FindHost::Modal(ModalKind::Compare)
            };
            view.open_find(host, true, window, cx);
            let q = std::env::var("KYDE_SHOT_QUERY").unwrap_or_else(|_| "fn".into());
            view.find
                .query
                .update(cx, |e, cx| e.set_content(q, Lang::PlainText, cx));
        }
        // The "What's New" changelog window (issue #71). Seeded with fixed release notes so
        // the shot is deterministic and needs no network; `KYDE_SHOT_RELEASES=<file>` renders
        // a real GitHub feed dump instead.
        "changelog" => {
            let seeded = std::env::var("KYDE_SHOT_RELEASES")
                .ok()
                .and_then(|f| std::fs::read_to_string(f).ok())
                .map(|body| update::parse_releases(&body))
                .filter(|r| !r.is_empty())
                .unwrap_or_else(|| {
                    ["2.5.0", "2.4.0", "2.3.0"]
                        .iter()
                        .enumerate()
                        .map(|(i, v)| update::ReleaseNote {
                            version: (*v).to_string(),
                            tag: format!("kyde-v{v}"),
                            title: format!("Kyde {v}"),
                            body: String::from(
                                "## Features\n\n* **compare:** side-by-side compare of any \
                                 two files ([#42](https://github.com/kyle-ssg/kyde/issues/42))\n\
                                 * **local history:** per-file snapshots independent of git\n\n\
                                 ## Bug Fixes\n\n* **editor:** keep the caret visible when \
                                 folding a region\n* **tree:** drop deleted paths from the \
                                 file tree\n",
                            ),
                            date: format!("2026-0{}-14", 7 - i),
                            page_url: format!("https://github.com/kyle-ssg/kyde/releases/tag/v{v}"),
                            prerelease: false,
                        })
                        .collect()
                });
            // Seed BEFORE opening: `open_changelog` only fetches when the list is empty, so
            // this keeps the shot offline and deterministic (no live feed racing it in).
            view.set_changelog(Ok(seeded), cx);
            view.open_changelog(cx);
        }
        // Browse a Rust file with ⌘ "held" over an import — the link underlines
        // (issue #26). Uses the debug hover forcer since shots can't hold keys.
        "imports" => {
            set_packs(view, &["rust"]);
            view.open_file(PathBuf::from("src/main.rs"), cx);
            view.browse.editor.update(cx, |e, cx| {
                e.force_link_hover(0);
                cx.notify();
            });
        }
        // The tab strip with more tabs than fit — the active tab must be
        // scrolled into view (strip overflows + scrolls; regression: the bar
        // sized itself to content and no scroll ever applied).
        "tab-scroll" => {
            set_packs(view, &["rust"]);
            for f in [
                "src/main.rs",
                "src/app.rs",
                "src/render.rs",
                "src/divider.rs",
                "src/views/browse.rs",
                "src/views/commit.rs",
                "src/views/diff_view.rs",
                "src/views/history.rs",
                "src/views/merge.rs",
                "src/views/compare.rs",
                "src/views/finder.rs",
                "src/views/tabs.rs",
            ] {
                view.open_file(PathBuf::from(f), cx);
            }
        }
        // History view: the commit log for the current branch, first commit selected so the
        // changed-files list + read-only diff are populated.
        // The History log. screenshots.sh passes a clone with a short feature branch merged
        // back `--no-ff` (KYDE_SHOT_REPO), so the graph has a real branch + merge to draw —
        // main's own history is squash-merged and draws as one line. Selects the branch's
        // first commit, diffed against its parent.
        "history" => {
            set_packs(view, &["rust"]);
            if let Ok(repo) = std::env::var("KYDE_SHOT_REPO") {
                view.open_project(PathBuf::from(repo), cx);
            }
            view.history.compare = CompareMode::Before;
            view.enter_history(cx);
            // The log loads off the UI thread — pick the commit once it's in.
            if let Some(load) = view.history.load.take() {
                cx.spawn(async move |this, cx| {
                    load.await;
                    this.update(cx, |view, cx| {
                        if let Some(i) = view
                            .history
                            .commits
                            .iter()
                            .position(|c| c.subject.starts_with("feat: ease the shimmer"))
                        {
                            view.select_history_commit(i, cx);
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
        // Browse view with the bottom terminal panel open, seeded with a couple of commands
        // so the shot shows a live shell (prompt + output), not a bare box.
        #[cfg(feature = "terminal")]
        "terminal" => {
            set_packs(view, &["rust"]);
            view.open_file(PathBuf::from("src/terminal.rs"), cx);
            view.term.panel.open = true;
            view.new_terminal_tab(cx);
            if let Some(t) = view.term.tabs.last() {
                t.read(cx).send_input("git status && ls src\n");
            }
            view.focus_active_terminal(window, cx);
            cx.notify();
        }
        // The Agents view: KYDE_SHOT_REPO as the project, KYDE_SHOT_WORKTREES (`:`-separated)
        // its worktrees, each running KYDE_SHOT_AGENT_CMD (screenshots.sh passes
        // scripts/shot-agent.sh; else a harmless git log) — the first worktree on screen and
        // working, the second waiting on you, the third working, the fourth done. Nothing is
        // saved (shots share one config dir). `agents-background` (manual, validation): the
        // last worktree on screen, its tab's background agent at work there and another one
        // finished (KYDE_SHOT_SUB picks one's work to show: `a1` / `a0`). `agents-groups`
        // (manual, validation): the project in a Work group, a folded Personal group of two
        // more, and one ungrouped — mid-drag onto Work's header. `agents-add` (manual,
        // validation): the sidebar footer's ⊕ menu open. `agents-model` (manual, validation):
        // the on-screen tab's model menu open, in its pane's bottom-right corner, beside its
        // quick actions. `agents-actions` (the site's hero): the Actions palette open over it,
        // on glass with KYDE_SHOT_OWN_FINDER; KYDE_SHOT_QUERY types into it. `agents-bulk`
        // (manual, validation): KYDE_SHOT_PROJECTS (`:`-separated git repos, no remote) as more
        // projects, made-up PRs for each, and the Pull Requests screen up — the first project
        // with a row unticked, the last folded. `agents-watch-menu` (manual, validation): the
        // same projects, the first watched, its `…` menu open. `agents-watching` (manual,
        // validation): the Pull Requests screen with the second project watched — GitHub just
        // checked, three hand-overs under it — and three PRs handed over to be watched. `agents-own-use` (manual, validation): the window of Kyde's
        // own Claude calls open, from the record in KYDE_AGENTS_DIR. `agents-cleanup`: the Clean
        // Up window ([`shot_cleanup`]).
        #[cfg(feature = "terminal")]
        "agents" | "agents-background" | "agents-code" | "agents-groups" | "agents-add"
        | "agents-model" | "agents-actions" | "agents-bulk" | "agents-watch-menu"
        | "agents-watching" | "agents-own-use" | "agents-cleanup" => {
            // Real paths, as git lists them (a symlinked fixture dir would show twice).
            let real = |p: PathBuf| p.canonicalize().unwrap_or(p);
            let root = std::env::var("KYDE_SHOT_REPO")
                .map(PathBuf::from)
                .ok()
                .or_else(|| view.repo_root.clone())
                .map(real)
                .unwrap_or_default();
            let wts: Vec<PathBuf> = std::env::var("KYDE_SHOT_WORKTREES")
                .unwrap_or_default()
                .split(':')
                .filter(|s| !s.is_empty())
                .map(|s| real(PathBuf::from(s)))
                .collect();
            view.agents.cfg.setup_done = true;
            view.agents.cfg.command = std::env::var("KYDE_SHOT_AGENT_CMD")
                .unwrap_or_else(|_| "git --no-pager log --oneline --graph --decorate -16".into());
            view.agents.cfg.spaces = vec![kyde_config::agents::Space {
                path: root.clone(),
                worktrees: wts.clone(),
                ..Default::default()
            }];
            view.agents.cfg.ensure_scratch();
            if name == "agents-groups" {
                let cfg = &mut view.agents.cfg;
                cfg.groups.clear();
                let work = cfg.add_group("Work");
                let personal = cfg.add_group("Personal");
                cfg.spaces[0].group = Some(work);
                for (folder, group) in [
                    ("blog", Some(personal)),
                    ("dotfiles", Some(personal)),
                    ("side-project", None),
                ] {
                    let p = std::env::temp_dir().join("kyde-shot-groups").join(folder);
                    let _ = std::fs::create_dir_all(&p);
                    let at = cfg.new_space_index();
                    cfg.spaces.insert(
                        at,
                        kyde_config::agents::Space {
                            path: real(p),
                            group,
                            ..Default::default()
                        },
                    );
                }
                cfg.groups[1].collapsed = true;
                let dragged = cfg.spaces.iter().find(|s| s.group.is_none() && !s.scratch);
                view.agents.drag = dragged.map(|s| SideDrag {
                    item: DragItem::Space(s.path.clone()),
                    from: gpui::point(px(0.0), px(0.0)),
                    active: true,
                    over: Some(DropOver::Group(work)),
                });
            }
            for (wt, title) in wts.iter().zip([
                "Ease the shimmer with smoothstep",
                "Set upstream on first push",
                "Review: tree rebuilds off the UI thread",
                "Whole-word toggle in find",
            ]) {
                view.agents
                    .cfg
                    .origins
                    .insert(wt.clone(), title.to_string());
            }
            view.open_project(root.clone(), cx);
            // Only the fixture's tab: the repo Kyde was launched on would read as a second
            // "kyde" project.
            view.open_projects.retain(|p| *p == root);
            view.switch_mode(Mode::Agents, cx);
            view.agents_select(root, cx);
            for wt in wts.iter().rev() {
                // Selecting a linked worktree doesn't start an agent there.
                view.agents_new_tab(wt.clone(), true, None, cx);
                view.agents_select(wt.clone(), cx);
            }
            for (i, wt) in wts.iter().enumerate() {
                let Some(t) = view
                    .agents
                    .tabs
                    .get_mut(wt)
                    .and_then(|g| g.tabs.first_mut())
                else {
                    continue;
                };
                // Each runs Claude Code on Opus, as its hook would say.
                t.model = Some("Opus 5.5".into());
                match i {
                    // The second worktree's agent asks to run a command, as the Claude Code
                    // hook would report it: "needs input".
                    1 => {
                        let ask = crate::agents::Hook::Blocked("Bash permission".into());
                        t.hook = Some((ask, std::time::Instant::now()));
                    }
                    // The fourth's has finished while you were on the first: "done".
                    3 => {
                        t.prompted = true;
                        t.unseen = true;
                    }
                    _ => {}
                }
            }
            if let (true, Some(home), Some(there)) =
                (name == "agents-background", wts.first(), wts.last())
            {
                // Its tab followed it there (from the first worktree).
                view.agents.tabs.remove(there);
                view.agents_new_tab(there.clone(), true, None, cx);
                if let Some(t) = view
                    .agents
                    .tabs
                    .get_mut(there)
                    .and_then(|g| g.tabs.first_mut())
                {
                    t.name = Some("Find bar polish".into());
                    use crate::agents::Step;
                    let tool = |name: &str, on: &str, note: Option<&str>, outcome| Step::Tool {
                        name: name.into(),
                        on: Some(on.into()),
                        note: note.map(Into::into),
                        outcome,
                    };
                    let failed =
                        Err("error[E0425]: cannot find value `whole` in this scope".into());
                    t.subs = vec![crate::agents::SubAgent {
                        id: "a1".into(),
                        worktree: Some(there.clone()),
                        uses: Vec::new(),
                        what: "Add a whole-word toggle to find".into(),
                        steps: vec![
                            Step::Said(
                                "I'll add the toggle next to the case-sensitive one.".into(),
                            ),
                            tool("Grep", "match_case", None, Some(Ok(()))),
                            tool("Read", "src/views/find.rs", None, Some(Ok(()))),
                            tool("Edit", "src/views/find.rs", Some("+18 −2"), Some(Ok(()))),
                            tool("Bash", "cargo check", None, Some(failed)),
                            Step::Said("A typo in the field name — fixing it.".into()),
                            tool("Edit", "src/views/find.rs", Some("+1 −1"), Some(Ok(()))),
                            tool("Bash", "cargo test -p kyde find", None, None),
                        ],
                        at: std::time::SystemTime::now(),
                    }];
                    let finished = crate::agents::SubAgent {
                        id: "a0".into(),
                        worktree: Some(there.clone()),
                        uses: Vec::new(),
                        what: "Map the find bar's key handling".into(),
                        steps: vec![Step::Said("The find bar's keys live in find.rs.".into())],
                        at: std::time::SystemTime::now(),
                    };
                    view.agents.done_subs = vec![crate::agents::DoneSub {
                        sub: finished,
                        tab: t.id.clone(),
                        home: home.clone(),
                        from: "Find bar polish".into(),
                        finished: true,
                    }];
                }
                // KYDE_SHOT_SUB: which of them is on screen (`a0` = the finished one).
                view.agents.sub_shown = std::env::var("KYDE_SHOT_SUB").ok();
                view.agents_select(there.clone(), cx);
            }
            if name == "agents-own-use" {
                view.agents_open_own_use(cx);
            }
            if name == "agents-cleanup" {
                // Opened once git is read and the agents have gone quiet, as when you open it:
                // what's ticked is worked out then.
                cx.spawn(async move |this, cx| {
                    let settle = std::time::Duration::from_secs(5);
                    cx.background_executor().timer(settle).await;
                    this.update(cx, shot_cleanup).ok();
                })
                .detach();
            }
            if matches!(
                name,
                "agents-bulk" | "agents-watch-menu" | "agents-watching"
            ) {
                use kyde_git::github::{PrActivity, PullRequest};
                let first = view.agents.cfg.spaces[0].path.clone();
                let more: Vec<PathBuf> = std::env::var("KYDE_SHOT_PROJECTS")
                    .unwrap_or_default()
                    .split(':')
                    .filter(|s| !s.is_empty())
                    .map(|s| real(PathBuf::from(s)))
                    .collect();
                for p in &more {
                    view.agents.cfg.spaces.push(kyde_config::agents::Space {
                        path: p.clone(),
                        ..Default::default()
                    });
                }
                // (number, title, author, branch, yours, unresolved threads)
                let pr = |(number, title, author, head, mine, unresolved): (
                    u64,
                    &str,
                    &str,
                    &str,
                    bool,
                    usize,
                )| PrActivity {
                    pr: PullRequest {
                        number,
                        title: title.into(),
                        url: String::new(),
                        author: author.into(),
                        head: head.into(),
                        draft: false,
                    },
                    mine,
                    asked: !mine,
                    head_oid: format!("o{number}"),
                    unresolved,
                    feedback_at: if mine { "2026-12-10T10:00:00Z" } else { "" }.into(),
                };
                let seeds = [
                    vec![
                        (
                            312,
                            "Fold the bulk window by project",
                            "sam",
                            "bulk-fold",
                            false,
                            0,
                        ),
                        (308, "Find: whole-word toggle", "ana", "find-word", false, 0),
                        (
                            305,
                            "Resume a worktree's sessions on open",
                            "you",
                            "resume",
                            true,
                            3,
                        ),
                    ],
                    vec![
                        (88, "Pricing page: annual toggle", "lee", "annual", false, 0),
                        (84, "Blog: RSS feed", "you", "rss", true, 1),
                    ],
                    vec![(
                        41,
                        "Rate-limit the webhook route",
                        "kim",
                        "rate-limit",
                        false,
                        0,
                    )],
                ];
                for (space, list) in std::iter::once(first.clone()).chain(more).zip(seeds) {
                    view.agents.git_spaces.insert(space.clone());
                    // Fresh, so nothing asks GitHub over the seeded lists.
                    view.agents
                        .pr_activity_at
                        .insert(space.clone(), std::time::Instant::now());
                    view.agents
                        .pr_activity
                        .insert(space, list.into_iter().map(pr).collect());
                }
                let spaces: Vec<PathBuf> = view
                    .agents
                    .cfg
                    .spaces
                    .iter()
                    .filter(|s| !s.scratch)
                    .map(|s| s.path.clone())
                    .collect();
                match name {
                    "agents-watch-menu" => {
                        view.agents.cfg.spaces[0].watch_prs = true;
                        view.open_menu(
                            gpui::point(px(150.0), px(110.0)),
                            MenuTarget::AgentSpace(first),
                            cx,
                        );
                    }
                    "agents-watching" => {
                        if let Some(s) = view
                            .agents
                            .cfg
                            .spaces
                            .iter_mut()
                            .find(|s| Some(&s.path) == spaces.get(1))
                        {
                            s.watch_prs = true;
                        }
                        for (space, n) in [(&spaces[0], 312), (&spaces[0], 305)]
                            .into_iter()
                            .chain(spaces.get(2).map(|s| (s, 41)))
                        {
                            let key = kyde_config::agents::pr_key(space, n);
                            view.agents.cfg.pr_acted.entry(key).or_default().follow = true;
                        }
                        // What watching did there: GitHub checked, two PRs handed over — the
                        // first review posted, the re-review's agent done with nothing posted.
                        if let Some(watched) = spaces.get(1) {
                            use kyde_config::agents::{Handover, HandoverKind, ReviewOutcome};
                            view.agents
                                .pr_read
                                .insert(watched.clone(), (std::time::Instant::now(), None));
                            let now = crate::agents::now_secs();
                            for (number, title, branch, what, mins, outcome) in [
                                (
                                    88,
                                    "Pricing page: annual toggle",
                                    "annual",
                                    HandoverKind::Review,
                                    95,
                                    Some(ReviewOutcome::Commented),
                                ),
                                (
                                    84,
                                    "Blog: RSS feed",
                                    "rss",
                                    HandoverKind::Comments(1),
                                    41,
                                    None,
                                ),
                                (
                                    88,
                                    "Pricing page: annual toggle",
                                    "annual",
                                    HandoverKind::Rereview,
                                    6,
                                    Some(ReviewOutcome::NotPosted),
                                ),
                            ] {
                                view.agents.cfg.note_handover(Handover {
                                    space: watched.clone(),
                                    number,
                                    title: title.into(),
                                    branch: branch.into(),
                                    what,
                                    at: now - mins * 60,
                                    outcome,
                                });
                            }
                        }
                        view.agents_bulk_open(cx);
                    }
                    _ => {
                        // One a colleague asked for in a Slack DM (a plugin handed it over).
                        view.agents.cfg.asked.insert(
                            kyde_config::agents::pr_key(&first, 308),
                            kyde_config::agents::Asked {
                                from: "ana on Slack".into(),
                                url: String::new(),
                            },
                        );
                        view.agents_bulk_open(cx);
                        view.agents.bulk_skip.insert((false, first, 308));
                        if let Some(last) = view.agents.cfg.spaces.last() {
                            view.agents.bulk_folded.insert(last.path.clone());
                        }
                    }
                }
            }
            // The first worktree's code, its title-bar crumb naming it — KYDE_SHOT_WT_MENU: with
            // the crumb's worktree menu open.
            if let (true, Some(wt)) = (name == "agents-code", wts.first()) {
                view.agents_open_code(wt.clone(), Some(Mode::Browse), cx);
                if std::env::var_os("KYDE_SHOT_WT_MENU").is_some() {
                    view.open_menu(gpui::point(px(300.0), px(36.0)), MenuTarget::Worktrees, cx);
                }
            }
            // The on-screen (first) worktree's tab's model menu, standing on its corner — its
            // turn over, with the quick actions picked for its PR and a pending release.
            if let (true, Some(wt)) = (name == "agents-model", wts.first()) {
                let tab = view
                    .agents
                    .tabs
                    .get_mut(wt)
                    .and_then(|g| g.tabs.first_mut());
                let id = tab.map(|t| {
                    let done = std::time::Instant::now();
                    t.hook = Some((crate::agents::Hook::Done, done));
                    t.actions_for = Some(done);
                    t.actions = crate::agents::quick_actions(&crate::agents::ActionFacts {
                        pr: Some((240, false)),
                        release: Some((230, "chore(main): release kyde 2.21.0".into())),
                        ..Default::default()
                    });
                    t.id.clone()
                });
                if let Some(id) = id {
                    let size = window.viewport_size();
                    let gap = px(theme::FRAME_GAP);
                    let at = gpui::point(size.width - gap - px(8.0), size.height - gap - px(26.0));
                    view.open_menu(at, MenuTarget::AgentModel(wt.clone(), id, None), cx);
                }
            }
            // The sidebar footer's ⊕ menu open, standing on the button. KYDE_SHOT_CLOUD: its
            // Continue Cloud Session ▸ open, the first worktree's tab continuing one.
            if name == "agents-add" {
                #[cfg(feature = "terminal")]
                let cloud = std::env::var_os("KYDE_SHOT_CLOUD").is_some();
                #[cfg(feature = "terminal")]
                if cloud {
                    // Git's listing lands after the menu opens.
                    let root = view.agents.cfg.spaces[0].path.clone();
                    view.agents.git_spaces.insert(root);
                    if let Some(t) = wts
                        .first()
                        .and_then(|wt| view.agents.tabs.get_mut(wt))
                        .and_then(|g| g.tabs.first_mut())
                    {
                        t.teleported = true;
                    }
                }
                let gap = px(theme::FRAME_GAP);
                let x = gap + px(view.agents.sidebar_w / 2.0) - px(8.0);
                let y = window.viewport_size().height - gap - px(34.0);
                view.open_menu(gpui::point(x, y), MenuTarget::AgentsAdd, cx);
                #[cfg(feature = "terminal")]
                if cloud {
                    view.open_menu_submenu(Submenu::Cloud, cx);
                }
            }
            if name == "agents-actions" {
                view.act_actions(&Actions, window, cx);
                if let Ok(q) = std::env::var("KYDE_SHOT_QUERY") {
                    view.finder.query.update(cx, |e, cx| {
                        e.set_content(q, Lang::PlainText, cx);
                    });
                }
            }
            cx.notify();
        }
        // (manual: needs `gh` + network) The Pull Requests tab on the open project's PR
        // KYDE_SHOT_PR — its conversation, merge box and Approve.
        "agents-pr" => {
            let root = view.repo_root.clone().unwrap_or_default();
            view.agents.cfg.setup_done = true;
            view.agents.cfg.spaces = vec![kyde_config::agents::Space {
                path: root.clone(),
                ..Default::default()
            }];
            view.switch_mode(Mode::Agents, cx);
            view.agents_show_tab(SideTab::Prs, cx);
            if let Some(n) = std::env::var("KYDE_SHOT_PR")
                .ok()
                .and_then(|n| n.parse().ok())
            {
                view.agents_select_gh(root, SideTab::Prs, n, cx);
            }
            cx.notify();
        }
        // (manual: needs `gh` + network) The CI tab on the open project's workflow runs, and
        // run KYDE_SHOT_RUN's jobs + failure log.
        "agents-ci" => {
            let root = view.repo_root.clone().unwrap_or_default();
            view.agents.cfg.setup_done = true;
            view.agents.cfg.spaces = vec![kyde_config::agents::Space {
                path: root.clone(),
                ..Default::default()
            }];
            view.switch_mode(Mode::Agents, cx);
            view.agents_show_tab(SideTab::Ci, cx);
            if let Some(id) = std::env::var("KYDE_SHOT_RUN")
                .ok()
                .and_then(|n| n.parse().ok())
            {
                view.agents_select_gh(root, SideTab::Ci, id, cx);
            }
            cx.notify();
        }
        // The merge-conflict window. KYDE_SHOT_REPO is a clone with an in-progress
        // conflicted merge (started by screenshots.sh). `merge-conflicts` shows the
        // conflicts-list stage; `merge` drills into the first file's 3-pane resolve
        // view with the non-conflicting changes applied (the toolbar's "All");
        // `merge-compare` (manual, debugging) shows the Left-and-Right compare pair.
        "merge" | "merge-conflicts" | "merge-compare" => {
            set_packs(view, &["rust"]);
            if let Ok(repo) = std::env::var("KYDE_SHOT_REPO") {
                view.open_project(PathBuf::from(repo), cx);
            }
            // The async refresh snapshot hasn't landed yet — seed the branch labels the
            // window's title/headers need (the same data the snapshot would deliver).
            if let Some(r) = view.repo() {
                view.current_branch = r.current_branch();
                view.merge.source = r.merging();
            }
            view.open_merge_window(cx);
            if name != "merge-conflicts" {
                view.select_merge_file(0, cx);
                view.merge_apply_clean(true, true, cx);
            }
            if name == "merge-compare" {
                // KYDE_SHOT_COMPARE picks the pair (debugging): left-middle /
                // right-middle (interactive) or the default read-only left-right.
                let mode = match std::env::var("KYDE_SHOT_COMPARE").as_deref() {
                    Ok("left-middle") => MergeCompare::LeftMiddle,
                    Ok("right-middle") => MergeCompare::RightMiddle,
                    _ => MergeCompare::LeftRight,
                };
                view.merge_set_compare(mode, cx);
                // For the default pair, leave the dropdown open too — this shot doubles
                // as the check that the deferred select panel paints ABOVE the panes.
                if mode == MergeCompare::LeftRight {
                    view.merge.compare_sel.show();
                }
            }
        }
        // Branch popup with a row's actions menu open (manual debug shot for the
        // click-a-branch → Checkout/Merge menu flow).
        "branch-menu" => {
            // Seed the current branch (the async refresh snapshot hasn't landed yet), so
            // the picked row — and the menu's "into X" label — match a real click.
            if let Some(r) = view.repo() {
                view.current_branch = r.current_branch();
            }
            view.toggle_branch_popup(window, cx);
            let target = view
                .branch
                .list
                .iter()
                .find(|b| view.current_branch.as_deref() != Some(b.as_str()))
                .cloned();
            if let Some(b) = target {
                view.open_menu(gpui::point(px(860.0), px(420.0)), MenuTarget::Branch(b), cx);
            }
        }
        // Projects landing welcome hero (the animated 3D KYDE logo + shimmer) — used by the
        // README welcome GIF. Force no project open so `render` takes the landing path; the
        // throwaway config has no recents, so it renders the animated hero (not the list).
        "welcome" => {
            view.repo_root = None;
            cx.notify();
        }
        other => eprintln!("KYDE_SHOT: unknown state {other:?}"),
    }
}

fn main() {
    // `kyde --agent-host <spec> <fd>`: an agent's host process (see agent_host.rs) — no UI.
    #[cfg(all(feature = "terminal", unix))]
    {
        let args: Vec<String> = std::env::args().collect();
        if args.get(1).map(String::as_str) == Some("--agent-host") {
            agent_host::host_main(
                args.get(2).map_or("", String::as_str),
                args.get(3).map_or("", String::as_str),
            );
        }
        // `ky agent <command> …`: the agents CLI (`ky agent` alone still opens ./agent).
        if args.get(1).map(String::as_str) == Some("agent")
            && args
                .get(2)
                .is_some_and(|c| agent_cli::COMMANDS.contains(&c.as_str()) || c == "--help")
        {
            std::process::exit(agent_cli::run(args.get(2..).unwrap_or_default()));
        }
        // `kyde pr review|fixed …`: pull requests from plugins and review agents.
        if args.get(1).map(String::as_str) == Some("pr")
            && args
                .get(2)
                .is_some_and(|c| pr_cli::COMMANDS.contains(&c.as_str()))
        {
            std::process::exit(pr_cli::run(args.get(2..).unwrap_or_default()));
        }
    }
    reexec_with_proper_name();
    set_app_name();
    install_crash_logger();
    // X11: no XIM where ibus only carries plain layouts (`platform::input_method`); held back
    // here, before any thread, and given back once gpui has connected below.
    #[cfg(target_os = "linux")]
    let xim = platform::input_method::hold_back_xim();
    // A path arg opens that project directly; no arg → the project you had open last (the
    // Projects landing view only when there's none to reopen). The path may be `.`, a
    // relative dir, or any subdirectory of a repo — resolve it to the repo's top level
    // (`git rev-parse --show-toplevel`, via Repo::discover). If it isn't inside a git repo,
    // fall back to the Projects view rather than a broken state.
    let initial = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .and_then(|p| Repo::discover(&p).ok())
        .map(|repo| repo.root().to_path_buf());

    // Single instance (issue #72): every open project is already a tab, so a second
    // `kyde <path>` hands the path to the running Kyde (which opens it as another tab and
    // comes forward) and exits here, before any window is created. Nothing listening → we
    // are the instance, and take the socket over below.
    #[cfg(unix)]
    let guarded = instance::enabled();
    #[cfg(unix)]
    if guarded {
        let req = initial
            .clone()
            .map_or(instance::Request::Activate, instance::Request::Open);
        if instance::try_send(&req) {
            return;
        }
    }

    // No path given (and not a screenshot run, which wants the landing view): reopen the
    // last project. After the single-instance hand-off, so a bare `ky` just brings a running
    // Kyde forward.
    #[cfg(feature = "terminal")]
    let given = initial.is_some();
    let initial = initial.or_else(|| {
        std::env::var_os("KYDE_SHOT")
            .is_none()
            .then(|| last_project(&projects::Recents::load().paths))
            .flatten()
    });

    let (km, first_run) = Keymap::load();

    // Linux: Text → Your desktop's draws every glyph as the desktop draws text. gpui keeps the
    // glyphs it draws for the whole run, so the rendering is chosen once, before the first one.
    #[cfg(target_os = "linux")]
    platform::desktop::text::choose_at_start(DesktopLook::load().desktop_text);

    let app = Application::new().with_assets(Assets);
    #[cfg(target_os = "linux")]
    platform::input_method::restore(xim);
    // Remote markdown-preview images need a real HttpClient (gpui's default bails);
    // only wired when the `remote-images` feature is built in. See remote_img.rs.
    #[cfg(feature = "remote-images")]
    let app = app.with_http_client(std::sync::Arc::new(remote_img::UreqClient::new()));
    app.run(move |cx: &mut App| {
        load_fonts(cx);
        set_dock_icon();
        apply_keymap(cx, &km);
        // Linux: a shortcut written with Shift binds as the active keyboard layout reports it;
        // learnt now and again on every layout switch.
        #[cfg(target_os = "linux")]
        {
            learn_keyboard_layout(cx);
            cx.on_keyboard_layout_change(learn_keyboard_layout).detach();
        }

        // Native macOS menu bar: app menu + File (Open / Recent Projects).
        cx.on_action(|_: &Quit, cx: &mut App| cx.quit());
        cx.set_menus(app_menus(&Recents::load()));
        // Dock right-click → "Recent Projects" submenu (refreshed on each open).
        cx.set_dock_menu(dock_menu(&Recents::load()));

        theme::persist_moved_palette();
        #[cfg(target_os = "macos")]
        platform::system_colors::sync();
        let bounds = Bounds::centered(None, gpui::size(px(1280.0), px(820.0)), cx);
        // Blessed expect: opening the one main window can only fail on a fatal startup condition
        // (no display / GPU surface), where panicking with a clear message is the right call.
        #[allow(clippy::expect_used)]
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    // Transparent titlebar so our chrome blends into the native window bar;
                    // traffic lights nudged down to center in our 40px header strip.
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some("Kyde".into()),
                        appears_transparent: true,
                        traffic_light_position: Some(gpui::point(px(16.0), px(16.0))),
                    }),
                    app_id: Some(APP_ID.into()),
                    // Client-side on Wayland, so GNOME's windows get a title bar at all.
                    window_decorations: chrome::requested_decorations(),
                    // macOS: gpui's own layer is see-through, so the system sidebar under its
                    // left side shows (`platform::glass`, which keeps the window itself opaque).
                    #[cfg(target_os = "macos")]
                    window_background: gpui::WindowBackgroundAppearance::Transparent,
                    ..Default::default()
                },
                {
                    let km = km.clone();
                    let initial = initial.clone();
                    move |_, cx| cx.new(|cx| Kyde::new(initial.clone(), km.clone(), first_run, cx))
                },
            )
            .expect("failed to open main window");
        set_window_icons();
        // Focus the root so global keybindings (Go to File, etc.) dispatch immediately.
        window
            .update(cx, |view, window, cx| {
                window.focus(&view.focus_handle(cx));
                cx.activate(true);
                #[cfg(target_os = "macos")]
                platform::glass::install(window);

                // Kyde opens into the Agents view, over the project it reopened or was given
                // (a screenshot run drives its own view). A worktree named on the command line
                // is selected there; else the agent last selected opens as the project.
                #[cfg(feature = "terminal")]
                if view.repo_root.is_some() && std::env::var_os("KYDE_SHOT").is_none() {
                    if given {
                        view.agents_track_project(cx);
                    } else if let Some(wt) = view.agents.selected.clone() {
                        view.agents_sync_project(wt, cx);
                    }
                    view.enter_agents(cx);
                }

                // Launched straight to an empty Projects screen (no repo arg, no recents,
                // and not mid first-run onboarding) → jump straight to the folder picker.
                if view.repo_root.is_none()
                    && view.recents.paths.is_empty()
                    && !view.onboarding.open
                {
                    view.pick_folder(cx);
                }

                // KYDE_SHOT=<name> drives the app into one fixed UI state for the
                // screenshot suite (scripts/screenshots.sh). Env-gated → zero cost on a
                // normal launch. Assumes the open project is this repo. The suite points
                // XDG_CONFIG_HOME at a throwaway dir, so the per-shot plugin install state
                // set here never touches the user's real ~/.config/kyde.
                if let Ok(shot) = std::env::var("KYDE_SHOT") {
                    apply_shot(view, &shot, window, cx);
                }

                // Re-sync git + open-file state whenever the window regains focus —
                // external tools may have edited files while we were in the background.
                // Fires on every activation change, so gate on becoming active.
                cx.observe_window_activation(window, |this, window, cx| {
                    if window.is_window_active() {
                        // The accent colour may have been changed in System Settings.
                        #[cfg(target_os = "macos")]
                        platform::system_colors::sync();
                        this.reload_external(cx);
                        this.recheck_update_if_stale(cx);
                    }
                })
                .detach();
                // macOS: the system switched between light and dark (or its colours changed).
                #[cfg(target_os = "macos")]
                cx.observe_window_appearance(window, |_this, _window, cx| {
                    platform::system_colors::sync();
                    cx.notify();
                })
                .detach();
            })
            .ok();

        // Become the instance later launches talk to (issue #72). The socket thread can't
        // touch gpui entities, so it only forwards over a channel to this foreground pump —
        // the terminal `EventProxy` / fs-watcher pattern. The guard lives in the task, so the
        // socket is unlinked when the app goes away.
        #[cfg(unix)]
        if guarded {
            let (tx, mut rx) = futures::channel::mpsc::unbounded::<instance::Request>();
            if let Some((guard, _thread)) = instance::listen(move |req| {
                let _ = tx.unbounded_send(req);
            }) {
                // The instance runs the plugins in `~/.kyde/plugins`, and stops them at quit.
                #[cfg(feature = "terminal")]
                {
                    let plugins = plugin_host::Plugins::start();
                    cx.on_app_quit(move |_| {
                        plugins.stop();
                        async {}
                    })
                    .detach();
                }
                cx.spawn(async move |cx| {
                    let _guard = guard;
                    while let Some(req) = futures::StreamExt::next(&mut rx).await {
                        let ok = window.update(cx, |view, window, cx| {
                            // A plugin's: it only joins a list — Kyde stays where it is.
                            if let instance::Request::Review { url, from } = req {
                                #[cfg(feature = "terminal")]
                                view.agents_asked(url, from, cx);
                                #[cfg(not(feature = "terminal"))]
                                let _ = (url, from);
                                return;
                            }
                            if let instance::Request::Open(path) = req {
                                view.open_folder(path, cx);
                                window.focus(&view.focus_handle(cx));
                            }
                            // Either way the user asked for Kyde — raise it.
                            window.activate_window();
                            cx.activate(true);
                        });
                        if ok.is_err() {
                            break; // main window gone — stop pumping
                        }
                    }
                })
                .detach();
            }
        }
    });
}

#[cfg(test)]
mod diff_layout_tests {
    use super::*;

    /// `hunk_starts` (the per-frame gutter layout, O(hunks)) must agree with the full
    /// `aligned_rows` layout: same row count, each start on its hunk's first row.
    #[test]
    fn hunk_starts_match_the_aligned_rows() {
        let before = "a\nb\nc\nd\ne\nf\ng\n";
        let after = "a\nB\nc\nd\nX\nY\nZ\ne\ng\nh\n";
        let d = FileDiff::compute(before, after);
        let rows = aligned_rows(&d);
        let (n, starts) = hunk_starts(&d);
        assert_eq!(n, rows.len());
        assert_eq!(starts.len(), d.hunks.len());
        for &(row, hi) in &starts {
            let h = &d.hunks[hi];
            let r = &rows[row];
            assert!(
                r.old == (!h.old_range.is_empty()).then_some(h.old_range.start)
                    && r.new == (!h.new_range.is_empty()).then_some(h.new_range.start),
                "hunk {hi} starts on row {row}"
            );
        }
    }
}

#[cfg(test)]
mod branch_tree_tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn slash_becomes_folder_under_sections() {
        let all = vec![
            "feat/compare".to_string(),
            "feat/stats".to_string(),
            "main".to_string(),
        ];
        let mut exp = HashSet::new();
        exp.insert("sec:local".to_string());
        exp.insert("sec:local/feat".to_string());
        let rows = branch_rows(&[], &all, &[], &exp, false);

        // Section root present.
        assert!(matches!(
            rows[0].node,
            BranchNode::Folder { section: true, .. }
        ));
        assert_eq!(rows[0].label, "Local");
        // A "feat" folder exists with the two leaves nested deeper.
        assert!(rows
            .iter()
            .any(|r| r.label == "feat"
                && matches!(r.node, BranchNode::Folder { section: false, .. })));
        let compare = rows.iter().find(|r| r.label == "compare").unwrap();
        assert!(matches!(&compare.node, BranchNode::Leaf { full } if full == "feat/compare"));
        // "main" is a top-level leaf in the section (depth 1).
        let main = rows.iter().find(|r| r.label == "main").unwrap();
        assert_eq!(main.depth, 1);
    }

    #[test]
    fn collapsed_section_hides_children() {
        let all = vec!["main".to_string()];
        let rows = branch_rows(&[], &all, &[], &HashSet::new(), false);
        // Only the collapsed "Local" root, no leaves.
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, "Local");
    }
}

/// Live-gpui smoke tests: run the real app headlessly (`TestAppContext`) so runtime panics
/// — re-entrant entity updates, wrong-phase calls, etc. — fail the build. Pure-function and
/// `perf_*` tests can't see these; this is the only category that exercises windows +
/// entities + the render cycle. See README "Performance" / CLAUDE.md.
#[cfg(test)]
mod gpui_smoke_tests {
    use super::*;
    use gpui::TestAppContext;

    /// Run a git command in `dir`, scrubbing the repo-pointing env (see `boot`).
    fn git(dir: &std::path::Path, args: &[&str]) {
        std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap();
    }

    /// Point local history at a throwaway data dir for the whole test binary, so smoke
    /// tests never read or write the developer's real `~/.local/share/kyde` store — the
    /// `refresh` external-change scan (and the boot-time store open) would otherwise land
    /// there. Idempotent + serialized (`Once`), so parallel tests agree on one value that's
    /// in place before any `Kyde::new` reads it.
    pub(crate) fn isolate_history() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            // Canonical (macOS's is behind a symlink), as git names the worktrees made in it.
            let tmp = std::env::temp_dir();
            let tmp = tmp.canonicalize().unwrap_or(tmp);
            let dir = tmp.join(format!("kyde-test-xdg-{}", std::process::id()));
            std::env::set_var("XDG_DATA_HOME", &dir);
            // Config too: the keymap / plugin / theme stores would otherwise read — and a test
            // that saves would overwrite — the developer's real ~/.config/kyde (CI has none).
            std::env::set_var("XDG_CONFIG_HOME", dir.join("config"));
            // …and the agents' state files / notes would land in the real ~/.kyde/agents.
            std::env::set_var("KYDE_AGENTS_DIR", dir.join("agents"));
        });
    }

    /// Build a `Kyde` window against a throwaway git repo, return its handle + a visual cx.
    fn boot(cx: &mut TestAppContext) -> (gpui::WindowHandle<Kyde>, std::path::PathBuf) {
        isolate_history();
        // A real temp git repo with one change, so the commit/diff/rollback screens populate.
        // Unique per boot() call: pid is shared across parallel test threads, so a bare-pid
        // dir races (tests remove_dir_all/create_dir_all the same path at once → flaky panic).
        static SMOKE_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let seq = SMOKE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("kyde-smoke-{}-{}", std::process::id(), seq));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(&dir)
                // Scrub the repo-pointing env git exports to hooks — inherited (e.g. under
                // the pre-push hook) it would redirect these commands to the kyde repo
                // itself instead of the temp dir. Mirrors kyde-git's `git_cmd`.
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .output()
                .unwrap();
        };
        run(&["init", "-q"]);
        run(&["config", "user.email", "t@t.t"]);
        run(&["config", "user.name", "t"]);
        std::fs::write(dir.join("app.tsx"), "const a = 1;\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-qm", "init"]);
        std::fs::write(dir.join("app.tsx"), "const a = 2;\n").unwrap();
        std::fs::write(dir.join("new.txt"), "new\n").unwrap();

        let km = Keymap::default();
        let root = Some(dir.clone());
        let handle = cx.add_window(move |_w, cx| Kyde::new(root.clone(), km.clone(), false, cx));
        cx.run_until_parked();
        (handle, dir)
    }

    /// A file path ⌘-clicked in a terminal opens in the editor — looked up off the UI thread,
    /// then shown as a tab of the project it's in.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn terminal_file_link_opens_in_the_editor(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.open_terminal_file(dir.join("app.tsx"), Some(1), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(k.mode == Mode::Browse);
                assert_eq!(k.browse.open_path, Some(PathBuf::from("app.tsx")));
            })
            .unwrap();
    }

    /// Selecting a worktree in Agents opens it as the project at once, and switching worktree
    /// from the code views selects it in Agents — in the same project tab, the same view; ⌥⌘O
    /// goes back to its agent; a folder you open joins Agents.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn code_views_and_agents_share_the_active_worktree(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let wt = dir.with_extension("wt");
        let other = dir.with_extension("other");
        let _ = std::fs::remove_dir_all(&wt);
        std::fs::create_dir_all(&other).unwrap();
        let added = std::process::Command::new("git")
            .args(["worktree", "add", "-q", "-b", "wt-branch"])
            .arg(&wt)
            .current_dir(&dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .status()
            .unwrap();
        assert!(added.success());
        handle
            .update(cx, |k, w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.command = "true".into();
                k.agents.cfg.spaces = vec![kyde_config::agents::Space {
                    path: dir.clone(),
                    worktrees: vec![wt.clone()],
                    ..Default::default()
                }];
                k.switch_mode(Mode::Agents, cx);
                k.agents_select(wt.clone(), cx);
                assert!(k.mode == Mode::Agents);
                assert_eq!(k.repo_root.as_ref(), Some(&wt));

                k.switch_mode(Mode::Commit, cx);
                k.switch_project(dir.clone(), cx);
                assert!(k.mode == Mode::Commit);
                assert_eq!(k.agents.selected.as_ref(), Some(&dir));
                assert_eq!(k.open_projects, vec![dir.clone()]);

                k.act_agent_toggle_code(&AgentToggleCode, w, cx);
                assert!(k.mode == Mode::Agents);
                assert_eq!(k.agents.selected.as_ref(), Some(&dir));

                // A folder opened (File → Open, the Projects view, Open… in the crumb) joins
                // Agents and shows its code.
                k.switch_mode(Mode::Browse, cx);
                k.open_folder(other.clone(), cx);
                assert!(k.mode == Mode::Browse);
                assert_eq!(k.repo_root.as_ref(), Some(&other));
                assert_eq!(k.agents.selected.as_ref(), Some(&other));
                assert!(k.agents.cfg.spaces.iter().any(|s| s.path == other));
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(&wt);
        let _ = std::fs::remove_dir_all(&other);
    }

    /// Enter in a confirmation window does what its primary button does (issue #162): the
    /// "Remove worktree?" window removes the worktree and closes.
    #[gpui::test]
    fn enter_confirms_the_remove_worktree_window(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let wt = PathBuf::from(format!("{}-wt", dir.display()));
        let added = std::process::Command::new("git")
            .args(["worktree", "add", "-q", "-b", "agent/enter"])
            .arg(&wt)
            .current_dir(&dir)
            .status()
            .unwrap();
        assert!(added.success());
        handle
            .update(cx, |k, _w, cx| {
                k.agents.removing = Some((dir.clone(), wt.clone()));
                k.open_modal_window(
                    ModalKind::RemoveWorktree,
                    "Remove Worktree",
                    480.0,
                    250.0,
                    cx,
                );
            })
            .unwrap();
        cx.run_until_parked();
        let modal = handle
            .update(cx, |k, _w, _cx| k.remove_wt_win)
            .unwrap()
            .expect("the confirmation window is open");
        cx.update_window(modal.into(), |_, window, cx| {
            window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
        })
        .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(k.remove_wt_win.is_none(), "window closed");
            })
            .unwrap();
        assert!(!wt.exists(), "Enter removed the worktree");
    }

    /// The row's × removes a worktree with nothing to lose without asking — but still asks
    /// when it's pinned, or when it has changes the row's (stale) counts haven't caught yet.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn removing_a_finished_worktree_skips_the_confirmation(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let wt = PathBuf::from(format!("{}-wt", dir.display()));
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(args)
                .current_dir(&dir)
                .status()
                .unwrap();
            assert!(ok.success());
        };
        git(&[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/done",
            wt.to_str().unwrap(),
        ]);
        // Its branch is on the remote: nothing to push.
        git(&["update-ref", "refs/remotes/origin/agent/done", "HEAD"]);
        let remove = |cx: &mut TestAppContext| {
            handle
                .update(cx, |k, _w, cx| {
                    k.agents.git.insert(wt.clone(), agents::WtGit::default());
                    k.agents_confirm_remove(dir.clone(), wt.clone(), cx);
                })
                .unwrap();
            cx.run_until_parked();
            handle
                .update(cx, |k, _w, cx| {
                    let asked = k.remove_wt_win.is_some();
                    k.agents.removing = None;
                    k.close_modal_window(ModalKind::RemoveWorktree, cx);
                    asked
                })
                .unwrap()
        };
        handle
            .update(cx, |k, _w, _cx| k.agents.cfg.pinned.insert(wt.clone()))
            .unwrap();
        assert!(remove(cx), "pinned: asks");
        handle
            .update(cx, |k, _w, _cx| k.agents.cfg.pinned.remove(&wt))
            .unwrap();
        std::fs::write(wt.join("new.txt"), "x").unwrap();
        assert!(
            remove(cx),
            "an uncommitted change the row hadn't seen: asks"
        );
        std::fs::remove_file(wt.join("new.txt")).unwrap();
        assert!(!remove(cx), "nothing to lose: no window");
        assert!(!wt.exists(), "…and it's removed");
    }

    /// A select's open list closes on a click outside it — and a click on the control while
    /// open closes it, rather than the outside-click closing it and the control reopening it.
    #[gpui::test]
    fn select_closes_on_click_outside(cx: &mut TestAppContext) {
        struct Host(ui::SelectState);
        impl Render for Host {
            fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let select = ui::select(
                    cx,
                    "sel",
                    120.0,
                    &["A", "B"],
                    Some(0),
                    &self.0,
                    |h: &mut Host| &mut h.0,
                    |_h, _cx| {},
                    |_h, _i, _cx| {},
                );
                div().size_full().child(
                    div()
                        .w(px(120.0))
                        .debug_selector(|| "sel".into())
                        .child(select),
                )
            }
        }
        let (host, vcx) = cx.add_window_view(|_w, cx| Host(ui::SelectState::new(cx)));
        let open = |vcx: &mut gpui::VisualTestContext| host.read_with(vcx, |h, _| h.0.is_open());
        let none = gpui::Modifiers::none();
        let control = vcx.debug_bounds("sel").expect("the select is on screen");
        vcx.simulate_click(control.center(), none);
        assert!(open(vcx));
        vcx.simulate_click(control.center(), none);
        assert!(!open(vcx), "the control toggles it shut");
        vcx.simulate_click(control.center(), none);
        let outside = gpui::point(control.center().x, control.bottom() + gpui::px(200.0));
        vcx.simulate_click(outside, none);
        assert!(!open(vcx), "a click outside closes it");
    }

    /// Renaming a FOLDER (issue #68) moves its whole subtree on disk and repoints every
    /// piece of Browse UI state that pointed under it — open tabs, the active/selected
    /// path, and the expanded set — to the new location.
    #[gpui::test]
    fn rename_folder_moves_subtree_and_repoints_state(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        std::fs::create_dir_all(dir.join("src/inner")).unwrap();
        std::fs::write(dir.join("src/inner/mod.rs"), "// mod\n").unwrap();
        handle
            .update(cx, |k, _w, cx| {
                k.refresh(cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, w, cx| {
                let inner = PathBuf::from("src/inner/mod.rs");
                k.open_file(inner.clone(), cx);
                k.browse.expanded.insert(PathBuf::from("src"));
                k.browse.expanded.insert(PathBuf::from("src/inner"));
                k.browse.selected_path = Some(inner.clone());
                // Rename the top folder `src` → `lib`.
                k.name_prompt = Some(NamePrompt::Rename(PathBuf::from("src")));
                k.name_input
                    .update(cx, |e, cx| e.set_content("lib".into(), Lang::PlainText, cx));
                k.confirm_name_prompt(w, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                // Moved on disk.
                assert!(dir.join("lib/inner/mod.rs").is_file());
                assert!(!dir.join("src").exists());
                // Tabs, selection, expansion all repointed under the new name.
                let moved = PathBuf::from("lib/inner/mod.rs");
                assert!(k.browse.open_tabs.contains(&moved));
                assert_eq!(k.browse.open_path.as_ref(), Some(&moved));
                assert_eq!(k.browse.selected_path.as_ref(), Some(&moved));
                assert!(k.browse.expanded.contains(&PathBuf::from("lib")));
                assert!(k.browse.expanded.contains(&PathBuf::from("lib/inner")));
                assert!(!k.browse.expanded.contains(&PathBuf::from("src")));
            })
            .unwrap();
    }

    /// Renaming a file opens with its name up to the extension selected, so typing replaces
    /// just that (#229).
    #[gpui::test]
    fn rename_prompt_types_over_the_file_stem(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, w, cx| {
                k.start_rename(PathBuf::from("app.tsx"), false, w, cx);
            })
            .unwrap();
        cx.refresh().unwrap();
        cx.run_until_parked();
        cx.simulate_input(handle.into(), "main");
        handle
            .update(cx, |k, _w, cx| {
                assert_eq!(k.name_input.read(cx).text(), "main.tsx");
            })
            .unwrap();
    }

    /// Tree drag & drop (issue #65): dropping a file onto a folder moves it there; a
    /// drop that's a no-op (already in that folder) or into a folder's own subtree is
    /// refused so it can't destroy the source.
    #[gpui::test]
    fn drag_drop_moves_into_folder_and_guards_bad_drops(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        std::fs::create_dir_all(dir.join("src/sub")).unwrap();
        std::fs::write(dir.join("src/sub/keep.rs"), "// keep\n").unwrap();
        std::fs::write(dir.join("top.txt"), "top\n").unwrap();
        handle.update(cx, |k, _w, cx| k.refresh(cx)).unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                // Move top.txt into src/.
                k.drop_onto_dir(PathBuf::from("top.txt"), PathBuf::from("src"), cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert!(dir.join("src/top.txt").is_file(), "file moved into folder");
        assert!(!dir.join("top.txt").exists(), "source is gone");

        handle
            .update(cx, |k, _w, cx| {
                // No-op: already inside src/.
                k.drop_onto_dir(PathBuf::from("src/top.txt"), PathBuf::from("src"), cx);
                // Refused: moving src into its own descendant would destroy it.
                k.drop_onto_dir(PathBuf::from("src"), PathBuf::from("src/sub"), cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert!(
            dir.join("src/top.txt").is_file(),
            "no-op drop kept the file"
        );
        assert!(
            dir.join("src/sub/keep.rs").is_file(),
            "self-descendant drop refused"
        );
        assert!(
            !dir.join("src/sub/src").exists(),
            "src was not moved into its child"
        );
    }

    /// File-tree clipboard (issue #67): Copy duplicates (auto-renaming on a clash), Cut
    /// moves and clears the clipboard, and a folder copies recursively.
    #[gpui::test]
    fn clipboard_copy_cut_paste_move_and_duplicate(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        std::fs::write(dir.join("a/x.txt"), "x\n").unwrap();
        handle.update(cx, |k, _w, cx| k.refresh(cx)).unwrap();
        cx.run_until_parked();

        // Copy a/x.txt, paste into b/ → b/x.txt appears, source stays.
        handle
            .update(cx, |k, _w, cx| {
                k.clip_paths(vec![PathBuf::from("a/x.txt")], false, cx);
                k.paste_into(PathBuf::from("b"), cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert!(dir.join("b/x.txt").is_file(), "copy pasted into b/");
        assert!(dir.join("a/x.txt").is_file(), "copy left the source");

        // Paste the same copy back into a/ (where it already lives) → auto-renamed.
        handle
            .update(cx, |k, _w, cx| {
                k.clip_paths(vec![PathBuf::from("a/x.txt")], false, cx);
                k.paste_into(PathBuf::from("a"), cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert!(
            dir.join("a/x copy.txt").is_file(),
            "clash auto-renamed to ' copy'"
        );

        // Cut folder a/ into b/ → b/a/x.txt appears, a/ is gone, clipboard cleared.
        handle
            .update(cx, |k, _w, cx| {
                k.clip_paths(vec![PathBuf::from("a")], true, cx);
                k.paste_into(PathBuf::from("b"), cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert!(
            dir.join("b/a/x.txt").is_file(),
            "cut moved the folder recursively"
        );
        assert!(!dir.join("a").exists(), "cut removed the source folder");
        handle
            .update(cx, |k, _w, _cx| {
                assert!(k.browse.clipboard.is_none(), "cut cleared the clipboard");
            })
            .unwrap();
    }

    /// Renaming a tracked file records it clearly in local history (issue #67 QA): the new
    /// path gets a "Renamed" marker and the old path a deletion tombstone.
    #[gpui::test]
    fn rename_shows_clearly_in_local_history(cx: &mut TestAppContext) {
        use kyde_local_history::EventKind;
        let (handle, dir) = boot(cx);
        // app.tsx is a tracked file in the boot repo; rename it.
        handle
            .update(cx, |k, _w, cx| {
                k.move_path(
                    std::path::Path::new("app.tsx"),
                    std::path::Path::new("renamed.tsx"),
                    "Renaming",
                    cx,
                );
            })
            .unwrap();
        cx.run_until_parked();
        assert!(dir.join("renamed.tsx").is_file());
        assert!(!dir.join("app.tsx").exists());
        handle
            .update(cx, |k, _w, _cx| {
                let store = k.lh.store.clone().unwrap();
                let s = store.lock().unwrap();
                let new_ev = s.events_for(std::path::Path::new("renamed.tsx"));
                assert!(
                    new_ev.iter().any(|e| e.label.as_deref() == Some("Renamed")),
                    "new path has a Renamed marker: {new_ev:?}"
                );
                let old_ev = s.events_for(std::path::Path::new("app.tsx"));
                assert!(
                    old_ev.iter().any(|e| e.kind == EventKind::Deleted),
                    "old path is tombstoned: {old_ev:?}"
                );
            })
            .unwrap();
    }

    /// A folder picker that couldn't open (Linux without an XDG desktop portal) says so on
    /// the error banner instead of silently doing nothing; a cancelled pick stays quiet.
    #[gpui::test]
    fn a_folder_picker_that_cannot_open_says_so(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.op_error = None;
                assert_eq!(k.picked_folder(Ok(None), cx), None);
                assert!(k.op_error.is_none(), "a cancelled pick is not an error");
                assert_eq!(
                    k.picked_folder(Ok(Some(vec![dir.clone()])), cx),
                    Some(dir.clone())
                );
                let missing = anyhow::anyhow!(
                    "Couldn't open file picker due to missing xdg-desktop-portal implementation."
                );
                assert_eq!(k.picked_folder(Err(missing), cx), None);
                let banner = k.op_error.clone().unwrap_or_default();
                assert!(
                    banner.starts_with("Opening the folder picker failed")
                        && banner.contains("xdg-desktop-portal"),
                    "{banner}"
                );
            })
            .unwrap();
    }

    /// Linux: a folder Kyde can't read is the one part of the project left unwatched, and
    /// the status bar says so instead of silently waiting for a window refocus.
    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn a_project_the_os_wont_watch_says_live_refresh_is_off(cx: &mut TestAppContext) {
        use std::os::unix::fs::PermissionsExt;
        let (handle, dir) = boot(cx);
        let locked = dir.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads anything, so there the watch still works and there is nothing to say.
        let unreadable = std::fs::read_dir(&locked).is_err();
        handle
            .update(cx, |k, _w, cx| {
                assert!(k.watch_off.is_none(), "the boot repo is watched");
                k.watch_root = None; // re-arm on the same project
                k.sync_fs_watcher(cx);
                if unreadable {
                    let off = k.watch_off.as_ref().expect("the gap is noted");
                    assert!(off.why.starts_with("Can't watch locked:"), "{}", off.why);
                    assert!(off.partial && k.fs_watcher.is_some(), "the rest is watched");
                }
            })
            .unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A window refocus rechecks for a release only once the last check is 15+ minutes old,
    /// and a recheck never re-raises the version the user dismissed — only a newer one.
    #[gpui::test]
    fn refocus_rechecks_for_an_update_once_stale(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        let rel = |v: &str| update::Release {
            version: v.into(),
            tag: format!("kyde-v{v}"),
            zip_url: String::new(),
            sha256_url: String::new(),
            page_url: String::new(),
        };
        handle
            .update(cx, |k, _w, cx| {
                let fresh = k.self_update.checked_at.expect("launch checks");
                k.recheck_update_if_stale(cx);
                assert_eq!(k.self_update.checked_at, Some(fresh), "fresh: no recheck");
                let stale = std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_mins(16))
                    .unwrap();
                k.self_update.checked_at = Some(stale);
                k.recheck_update_if_stale(cx);
                assert!(k.self_update.checked_at > Some(stale), "stale: rechecks");

                k.self_update.available = Some(rel("9.9.9"));
                k.dismiss_update(cx);
                k.offer_update(rel("9.9.9"), cx);
                assert!(k.self_update.available.is_none(), "dismissed stays hidden");
                k.offer_update(rel("9.9.10"), cx);
                let offered = k.self_update.available.as_ref().map(|r| r.version.as_str());
                assert_eq!(offered, Some("9.9.10"), "a newer release still shows");
            })
            .unwrap();
    }

    /// The update banner's Download with no zip to fetch (every non-macOS build) opens the
    /// release page through the system's URL handler, not a shelled-out macOS `open`.
    #[gpui::test]
    fn update_download_without_a_zip_opens_the_release_page(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        let page = "https://github.com/kyle-ssg/kyde/releases/tag/kyde-v9.9.9";
        handle
            .update(cx, |k, _w, cx| {
                k.self_update.available = Some(update::Release {
                    version: "9.9.9".into(),
                    tag: "kyde-v9.9.9".into(),
                    zip_url: String::new(),
                    sha256_url: String::new(),
                    page_url: page.into(),
                });
                k.do_update(cx);
                assert!(!k.self_update.updating, "nothing to download");
            })
            .unwrap();
        assert_eq!(cx.opened_url().as_deref(), Some(page));
    }

    /// Pasting raw image data (e.g. a screenshot on the clipboard) writes it as an image
    /// file in the target folder — into the folder itself, and (regression) into a folder
    /// even when the paste target resolves to a FILE, without the "not a directory" error.
    #[gpui::test]
    fn paste_clipboard_image_writes_a_file(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        // A tiny valid-enough PNG byte blob — the paste writes bytes verbatim, it doesn't decode.
        let png = b"\x89PNG\r\n\x1a\n-fake-image-bytes".to_vec();
        handle
            .update(cx, |k, _w, cx| {
                let img = gpui::Image::from_bytes(gpui::ImageFormat::Png, png.clone());
                cx.write_to_clipboard(gpui::ClipboardItem::new_image(&img));
                // Nothing on the internal clipboard, so paste falls through to image data.
                assert!(k.browse.clipboard.is_none());
                k.paste_into(PathBuf::from("assets"), cx);
            })
            .unwrap();
        cx.run_until_parked();
        let into_folder = dir.join("assets/image.png");
        assert!(into_folder.is_file(), "image pasted into the folder");
        assert_eq!(std::fs::read(&into_folder).unwrap(), png);

        // Regression: a paste target that is a FILE must resolve to its parent folder, not
        // error with "not a directory".
        std::fs::write(dir.join("note.txt"), "hi\n").unwrap();
        handle
            .update(cx, |k, _w, cx| {
                let img = gpui::Image::from_bytes(gpui::ImageFormat::Png, png.clone());
                cx.write_to_clipboard(gpui::ClipboardItem::new_image(&img));
                k.paste_into(PathBuf::from("note.txt"), cx);
                assert!(k.op_error.is_none(), "no paste error: {:?}", k.op_error);
            })
            .unwrap();
        cx.run_until_parked();
        assert!(
            dir.join("image.png").is_file(),
            "file-target paste landed in the parent"
        );
    }

    /// New File / New Folder must work in a plain folder with NO git repo (they're pure
    /// filesystem ops), and a created-but-still-empty folder must show in the Browse
    /// tree (file-derived trees can't see empty dirs — `extra_dirs` carries them).
    #[gpui::test]
    fn new_file_and_folder_work_in_a_plain_non_git_folder(cx: &mut TestAppContext) {
        isolate_history();
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("kyde-plain-{}-{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("readme.md"), "hi\n").unwrap();

        let km = Keymap::default();
        let root = Some(dir.clone());
        let handle = cx.add_window(move |_w, cx| Kyde::new(root.clone(), km.clone(), false, cx));
        cx.run_until_parked();
        handle
            .update(cx, |k, w, cx| {
                // The non-git filesystem walk populated the tree.
                assert!(k.browse.all_files.contains(&PathBuf::from("readme.md")));

                // New File at the project root.
                k.name_prompt = Some(NamePrompt::NewFile(PathBuf::new()));
                k.name_input.update(cx, |e, cx| {
                    e.set_content("hello.ts".into(), Lang::PlainText, cx);
                });
                k.confirm_name_prompt(w, cx);
                assert_eq!(std::fs::read_to_string(dir.join("hello.ts")).unwrap(), "");

                // New Folder at the project root.
                k.name_prompt = Some(NamePrompt::NewFolder(PathBuf::new()));
                k.name_input.update(cx, |e, cx| {
                    e.set_content("docs".into(), Lang::PlainText, cx);
                });
                k.confirm_name_prompt(w, cx);
                assert!(dir.join("docs").is_dir());
                assert!(k.browse.extra_dirs.contains(&PathBuf::from("docs")));
            })
            .unwrap();
        cx.run_until_parked(); // the refreshes' snapshots land
        handle
            .update(cx, |k, _w, _cx| {
                assert!(k.browse.all_files.contains(&PathBuf::from("hello.ts")));
                // The EMPTY folder is a visible tree row.
                let rows = k.browse.tree.visible(&k.browse.expanded);
                assert!(
                    rows.iter()
                        .any(|r| r.path.as_os_str() == "docs" && r.is_dir),
                    "empty new folder shows in the tree"
                );
            })
            .unwrap();
    }

    /// A plain (non-git) folder reports `is_git == false`, and `do_git_init` turns it into a
    /// real repo so the full git UI comes to life (issue #66).
    #[gpui::test]
    fn non_git_folder_flags_and_git_init_makes_a_repo(cx: &mut TestAppContext) {
        isolate_history();
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("kyde-nogit-{}-{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("readme.md"), "hi\n").unwrap();

        let km = Keymap::default();
        let root = Some(dir.clone());
        let handle = cx.add_window(move |_w, cx| Kyde::new(root.clone(), km.clone(), false, cx));
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(!k.is_git, "a plain folder is not a git repo");
                // The Browse tree still works (filesystem walk).
                assert!(k.browse.all_files.contains(&PathBuf::from("readme.md")));
            })
            .unwrap();
        // git init here, then refresh flips the flag.
        handle.update(cx, |k, _w, cx| k.do_git_init(cx)).unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(dir.join(".git").is_dir(), "git init created .git");
                assert!(k.is_git, "is_git flips true after init");
            })
            .unwrap();
    }

    /// "Initialize Git Repository" on a folder with more files than the Browse walk lists
    /// asks first — git would list each one as an untracked change (#137).
    #[gpui::test]
    fn git_init_on_a_huge_folder_asks_first(cx: &mut TestAppContext) {
        isolate_history();
        let dir = std::env::temp_dir().join(format!("kyde-bigdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let km = Keymap::default();
        let root = Some(dir.clone());
        let handle = cx.add_window(move |_w, cx| Kyde::new(root.clone(), km.clone(), false, cx));
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                // What the walk reports when it hits its cap (cheaper than 20k real files).
                k.browse.all_files = vec![PathBuf::from("f"); DIR_WALK_CAP];
                k.request_git_init(cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert!(k.git_init_win.is_some(), "confirmation window opens");
                assert!(!dir.join(".git").exists(), "nothing initialized yet");
                k.confirm_git_init(cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert!(dir.join(".git").is_dir(), "Initialize Anyway runs git init");
    }

    /// The Create-New-Branch dialog (type a name → Create) must create + switch to the branch,
    /// and a typed space becomes a hyphen (git rejects spaces). Guards "New Branch does
    /// nothing" + the space-in-name error.
    #[gpui::test]
    fn new_branch_dialog_creates_and_slugifies(cx: &mut TestAppContext) {
        assert_eq!(slugify_branch("  new branch "), "new-branch");
        assert_eq!(
            slugify_branch("feat/compare-overrides"),
            "feat/compare-overrides"
        );
        // Pasting a commit subject: `:` and spaces are git-forbidden → hyphens, runs collapsed.
        assert_eq!(
            slugify_branch("fix: new branch shows whole repo"),
            "fix-new-branch-shows-whole-repo"
        );
        // Other forbidden chars + sequences are sanitised; namespacing slash preserved.
        assert_eq!(slugify_branch("wip/foo?*bar~baz"), "wip/foo-bar-baz");
        assert_eq!(slugify_branch("a..b@{c"), "a.b-c");
        assert_eq!(slugify_branch("///lead..trail///"), "lead.trail");
        assert_eq!(slugify_branch("hotfix.lock"), "hotfix");

        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.open_new_branch(cx);
                // Type a name with a space — it should be slugified on Create.
                k.branch.query.update(cx, |e, cx| {
                    e.set_content("new branch".into(), Lang::PlainText, cx);
                });
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| k.do_create_branch(cx))
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert_eq!(k.current_branch.as_deref(), Some("new-branch"));
                assert!(
                    k.new_branch_win.is_none(),
                    "dialog should close after Create"
                );
            })
            .unwrap();
    }

    /// Controller state machine: the (now asynchronous) `refresh` must, after the background
    /// snapshot lands, populate the changed-files list, the file tree, the branch, and
    /// auto-select the first change into a diff. Guards the whole `refresh` → `RepoSnapshot`
    /// → `apply_snapshot` → `select` pipeline (`boot` waits for it via `run_until_parked`).
    #[gpui::test]
    fn refresh_populates_changed_files_tree_and_selection(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                assert!(
                    k.files.iter().any(|f| f.path.ends_with("app.tsx")),
                    "the modified file should appear in the changed-files list"
                );
                assert!(
                    k.files.iter().any(|f| f.path.ends_with("new.txt")),
                    "the untracked file should appear in the changed-files list"
                );
                assert!(
                    k.browse.all_files.iter().any(|p| p.ends_with("app.tsx")),
                    "the file tree should be populated from ls-files"
                );
                assert!(k.current_branch.is_some(), "branch should be read");
                assert!(k.selected.is_some(), "a change should be auto-selected");
                assert!(k.op_error.is_none(), "a clean status read shows no banner");
                // The diff is only computed where it's shown — the Commit view.
                k.enter_commit(cx);
                assert!(
                    k.diff.current.is_some(),
                    "the selected change should load a diff model"
                );
            })
            .unwrap();
    }

    /// The `pending_error` mechanism: because `refresh` is asynchronous, an operation error
    /// set alongside it (rollback/pull/push/branch) can't be written straight to `op_error`
    /// — the background status read would clear it. Stashing it in `pending_error` must
    /// survive exactly that refresh (re-applied by `apply_snapshot`), then a later clean
    /// refresh clears the banner.
    #[gpui::test]
    fn pending_error_survives_the_refresh_then_clears(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.pending_error = Some("Rollback failed for 1 file(s): x".into());
                k.refresh(cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert_eq!(
                    k.op_error.as_deref(),
                    Some("Rollback failed for 1 file(s): x"),
                    "the stashed error must be shown after the refresh clears the banner"
                );
                assert!(
                    k.pending_error.is_none(),
                    "pending_error is consumed exactly once"
                );
            })
            .unwrap();
        // A subsequent clean refresh clears the transient banner.
        handle.update(cx, |k, _w, cx| k.refresh(cx)).unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(
                    k.op_error.is_none(),
                    "the next successful refresh clears the banner"
                );
            })
            .unwrap();
    }

    /// Dragging an editor tab onto another moves it there — through real mouse events on the
    /// rendered tab strip — and the active tab stays active.
    #[gpui::test]
    fn dragging_an_editor_tab_reorders_the_strip(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.open_file(PathBuf::from("app.tsx"), cx);
                k.open_file(PathBuf::from("new.txt"), cx);
                k.browse.preview_tab = None;
            })
            .unwrap();
        cx.run_until_parked();
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();
        // Paint a frame with both tabs in it (opening them alone doesn't redraw).
        vcx.update(|w, _| w.refresh());
        vcx.run_until_parked();
        let from = vcx.debug_bounds("tab-new.txt").expect("new.txt's tab");
        let onto = vcx.debug_bounds("tab-app.tsx").expect("app.tsx's tab");
        let none = gpui::Modifiers::none();
        vcx.simulate_mouse_down(from.center(), gpui::MouseButton::Left, none);
        let step = gpui::point(from.center().x - gpui::px(8.0), from.center().y);
        vcx.simulate_mouse_move(step, gpui::MouseButton::Left, none);
        vcx.simulate_mouse_move(onto.center(), gpui::MouseButton::Left, none);
        vcx.simulate_mouse_up(onto.center(), gpui::MouseButton::Left, none);
        handle
            .update(&mut vcx, |k, _w, _cx| {
                let order = [PathBuf::from("new.txt"), PathBuf::from("app.tsx")];
                assert_eq!(k.browse.open_tabs, order);
                assert_eq!(k.browse.open_path, Some(PathBuf::from("new.txt")));
            })
            .unwrap();
    }

    /// A picture bigger than its pane, whatever its shape, opens with all of it in view, and
    /// leaves the pane the size it was: a tall one hung off the bottom, and a wide one
    /// stretched the pane past the window's right edge, taking the zoom controls with it.
    #[gpui::test]
    fn a_big_image_opens_with_the_whole_picture_in_its_pane(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let shapes = [("tall.png", 100, 4000), ("wide.png", 4000, 500)];
        for (name, w, h) in shapes {
            image::RgbaImage::new(w, h).save(dir.join(name)).unwrap();
        }
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        for (mode, which) in [
            (Mode::Browse, ImagePane::Browse),
            (Mode::Commit, ImagePane::Diff),
        ] {
            for (name, ..) in shapes {
                handle
                    .update(&mut vcx, |k, _w, cx| {
                        k.switch_mode(mode, cx);
                        match mode {
                            Mode::Browse => k.open_file(PathBuf::from(name), cx),
                            _ => k.diff.image = Some(PathBuf::from(name)),
                        }
                    })
                    .unwrap();
                // The picture loads, then the pane's size is known a frame after it paints.
                for _ in 0..4 {
                    vcx.update(|w, _| w.refresh());
                    vcx.run_until_parked();
                }
                let (pane, window) = handle
                    .update(&mut vcx, |k, w, _cx| {
                        (k.image_zoom(which).pane_bounds(), w.viewport_size())
                    })
                    .unwrap();
                let picture = vcx.debug_bounds("image-preview").expect("the picture");
                assert!(pane.size.height > gpui::px(100.0), "{name}: {pane:?}");
                assert!(
                    pane.right() <= window.width && pane.bottom() <= window.height,
                    "{name}: the pane {pane:?} is bigger than the window {window:?}"
                );
                assert!(
                    pane.contains(&picture.origin) && pane.contains(&picture.bottom_right()),
                    "{name}: the picture {picture:?} hangs out of its pane {pane:?}"
                );
                // Zoomed, the picture overflows and scrolls; the pane still doesn't move.
                handle
                    .update(&mut vcx, |k, _w, cx| {
                        let abs = k.repo_root.clone().unwrap().join(name);
                        k.image_zoom(which).preset(abs, 2.0);
                        cx.notify();
                    })
                    .unwrap();
                vcx.run_until_parked();
                let after = handle
                    .update(&mut vcx, |k, _w, _cx| k.image_zoom(which).pane_bounds())
                    .unwrap();
                assert_eq!(after, pane, "{name}: zooming resized the pane");
            }
        }
    }

    /// Tab state machine: opening files appends unique permanent tabs and activates the last;
    /// closing a non-active tab leaves the active one; closing the active tab falls back to a
    /// neighbour; closing the last empties the editor.
    #[gpui::test]
    fn open_and_close_tabs_tracks_active_tab(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.open_file(PathBuf::from("app.tsx"), cx);
                k.open_file(PathBuf::from("new.txt"), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert_eq!(k.browse.open_tabs.len(), 2, "two distinct files → two tabs");
                assert!(
                    k.browse
                        .open_path
                        .as_ref()
                        .is_some_and(|p| p.ends_with("new.txt")),
                    "the last-opened file is active"
                );
                // Close the non-active tab (app.tsx, index 0): active stays new.txt.
                k.close_tab(0, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert_eq!(k.browse.open_tabs.len(), 1);
                assert!(k
                    .browse
                    .open_path
                    .as_ref()
                    .is_some_and(|p| p.ends_with("new.txt")));
                // Close the last (active) tab → editor cleared.
                k.close_tab(0, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(
                    k.browse.open_tabs.is_empty(),
                    "closing the last tab empties the list"
                );
                assert!(k.browse.open_path.is_none(), "nothing is active");
            })
            .unwrap();
    }

    /// A snapshot landing while the finder is open must recompute its results: `refresh` is
    /// asynchronous, so a finder opened before the background read finishes would otherwise
    /// show empty/stale results (matched against the old `all_files`) until the next
    /// keystroke. Caught live — the go-to-file screenshot state rendered zero rows.
    #[gpui::test]
    fn snapshot_landing_recomputes_open_finder(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                // Simulate "opened before the first snapshot landed": stale-empty file list.
                k.browse.all_files.clear();
                k.finder.open = true;
                k.finder.mode = FinderMode::Files;
                k.finder
                    .query
                    .update(cx, |e, cx| e.set_content("app".into(), Lang::PlainText, cx));
                k.recompute_finder(cx);
                assert!(
                    k.finder.results.is_empty(),
                    "sanity: nothing to match before the snapshot"
                );
                k.refresh(cx);
            })
            .unwrap();
        cx.run_until_parked(); // let the background snapshot land
        handle
            .update(cx, |k, _w, _cx| {
                assert!(
                    k.finder.results.iter().any(|p| p.ends_with("app.tsx")),
                    "the landing snapshot must refresh the open finder's results"
                );
            })
            .unwrap();
    }

    /// IME composition: each marked-text update replaces the PREVIOUS marked region, and the
    /// IME's selection is relative to that region — the selection must be anchored at the
    /// region's START on both ends. (It was anchored at `range.end` on the end, overshooting
    /// by the old marked text's length on every update — walking the selection past the
    /// composed text and, eventually, the buffer.)
    #[gpui::test]
    fn ime_composition_keeps_selection_inside_marked_text(cx: &mut TestAppContext) {
        use gpui::EntityInputHandler;
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, window, cx| {
                k.open_file(PathBuf::from("app.tsx"), cx); // content: "const a = 2;\n"
                k.browse.editor.update(cx, |e, cx| {
                    e.select_range(3..3, cx); // caret inside the buffer
                                              // First composition update: no marked text yet → replaces the caret.
                    e.replace_and_mark_text_in_range(None, "ni", Some(0..2), window, cx);
                    assert_eq!(e.selection(), 3..5, "selection covers the marked text");
                    // Second update replaces the marked region ("ni" → "niho"). Selection
                    // must cover the new marked text — 3..7, not 3..9 (the old overshoot).
                    e.replace_and_mark_text_in_range(None, "niho", Some(0..4), window, cx);
                    assert_eq!(
                        e.selection(),
                        3..7,
                        "selection must be anchored at the marked region's start"
                    );
                    assert!(e.selection().end <= e.text().len());
                });
            })
            .unwrap();
    }

    /// The sort ops (issues #43/#41): Sort Lines rewrites the selected block
    /// alphabetically and keeps it selected; Sort Object Keys rewrites the object
    /// at the caret. Both go through `replace_range_text` (one undo step) and are
    /// gated to Browse with a file open.
    #[gpui::test]
    fn sort_ops_rewrite_selection_and_object(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.open_file(PathBuf::from("app.tsx"), cx); // sets open_path (the op gate)
                                                           // Sort Lines on a plain buffer.
                k.browse.editor.update(cx, |e, cx| {
                    e.set_content("b\nB\na\n".into(), Lang::PlainText, cx);
                    e.select_range(0..6, cx);
                });
                k.sort_selected_lines(cx);
                let ed = k.browse.editor.read(cx);
                assert_eq!(ed.text(), "a\nB\nb\n");
                assert_eq!(ed.selection(), 0..5, "sorted block stays selected");
                // Sort Object Keys at the caret (lang set explicitly — the op must
                // not depend on the machine's installed-plugins config).
                k.browse.editor.update(cx, |e, cx| {
                    e.set_content("{\n  \"b\": 1,\n  \"a\": 2\n}".into(), Lang::Json, cx);
                    e.select_range(1..1, cx);
                });
                k.sort_object_keys_at_caret(cx);
                assert_eq!(
                    k.browse.editor.read(cx).text(),
                    "{\n  \"a\": 2,\n  \"b\": 1\n}"
                );
                // "Sort Lines" with the selection inside a JSON object delegates to
                // the key sort (#43) — a textual line sort would strand the commas.
                k.browse.editor.update(cx, |e, cx| {
                    e.set_content("{\n  \"b\": 1,\n  \"a\": 2\n}".into(), Lang::Json, cx);
                    e.select_range(2..20, cx);
                });
                k.sort_selected_lines(cx);
                assert_eq!(
                    k.browse.editor.read(cx).text(),
                    "{\n  \"a\": 2,\n  \"b\": 1\n}",
                    "line sort inside an object must key-sort, not text-sort"
                );
                // Guard: outside Browse the ops are inert.
                k.mode = Mode::Commit;
                k.browse
                    .editor
                    .update(cx, |e, cx| e.select_range(0..10, cx));
                k.sort_selected_lines(cx);
                assert_eq!(
                    k.browse.editor.read(cx).text(),
                    "{\n  \"a\": 2,\n  \"b\": 1\n}",
                    "no sorting outside Browse"
                );
            })
            .unwrap();
    }

    /// Reformat Code from the actions palette pretty-prints the open JSON file — even as
    /// `PlainText` (no JSON pack) — and JSON that doesn't parse stays untouched while the
    /// banner says where it broke.
    #[gpui::test]
    fn reformat_pretty_prints_json_from_the_palette(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        std::fs::write(dir.join("data.json"), "{}").unwrap();
        handle
            .update(cx, |k, w, cx| {
                k.open_file(PathBuf::from("data.json"), cx);
                let set = |k: &mut Kyde, text: &str, cx: &mut Context<Kyde>| {
                    k.browse.editor.update(cx, |e, cx| {
                        e.set_content(text.into(), Lang::PlainText, cx);
                    });
                };
                set(k, r#"{"a":1,"b":[true]}"#, cx);
                k.run_palette(PaletteAction::Reformat, w, cx);
                assert_eq!(
                    k.browse.editor.read(cx).text(),
                    "{\n  \"a\": 1,\n  \"b\": [\n    true\n  ]\n}"
                );
                set(k, "{\"a\" 1}", cx);
                k.run_palette(PaletteAction::Reformat, w, cx);
                assert_eq!(k.browse.editor.read(cx).text(), "{\"a\" 1}");
                assert_eq!(
                    k.op_error.as_deref(),
                    Some("Can't reformat: invalid JSON at line 1, column 6: expected ':'")
                );
            })
            .unwrap();
    }

    /// Compare two files (issue #42): `open_compare` diffs them, the gutter's
    /// apply copies a hunk either direction (writing the TARGET file to disk and
    /// re-diffing in place), and the pair converges to zero differences.
    #[gpui::test]
    fn compare_applies_hunks_both_directions(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        std::fs::write(dir.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(dir.join("b.txt"), "one\nTWO\nthree\nfour\n").unwrap();
        handle
            .update(cx, |k, _w, cx| {
                k.open_compare(PathBuf::from("a.txt"), PathBuf::from("b.txt"), cx);
                let d = k.compare.diff.as_ref().unwrap();
                assert_eq!(d.hunks.len(), 2, "two→TWO + the trailing four");
                // « — the LEFT file takes the right side's hunk 0 (two → TWO).
                k.compare_apply_hunk(0, false, cx);
                assert_eq!(
                    std::fs::read_to_string(dir.join("a.txt")).unwrap(),
                    "one\nTWO\nthree\n"
                );
                assert_eq!(
                    k.compare.diff.as_ref().unwrap().hunks.len(),
                    1,
                    "re-diffed after the apply"
                );
                // » — the RIGHT file takes the left side for the remaining hunk
                // (drops its extra "four" line).
                k.compare_apply_hunk(0, true, cx);
                assert_eq!(
                    std::fs::read_to_string(dir.join("b.txt")).unwrap(),
                    "one\nTWO\nthree\n"
                );
                assert!(k.compare.diff.as_ref().unwrap().hunks.is_empty());
            })
            .unwrap();
    }

    /// Find in every diff view (issue #86): ⌘R over the editable working pane opens
    /// replace, over the read-only base pane it downgrades to find; matches paint on the
    /// find layer without clobbering the diff's word tint; and a bar hosted by a modal
    /// (Compare) goes away with its window.
    #[gpui::test]
    fn find_targets_any_diff_pane_and_modal(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let set_query = |k: &mut Kyde, q: &str, cx: &mut Context<Kyde>| {
            k.find
                .query
                .update(cx, |e, cx| e.set_content(q.into(), Lang::PlainText, cx));
        };
        handle
            .update(cx, |k, w, cx| {
                k.enter_commit(cx);
                let i = k.files.iter().position(|f| f.path.ends_with("app.tsx"));
                k.select_with(i.unwrap(), Some(cx));
                k.open_find(FindHost::Main, true, w, cx);
                assert_eq!(k.find.target.as_ref(), Some(&k.diff.right));
                assert!(k.find.replace, "working pane is editable → replace row");
                set_query(k, "const", cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, w, cx| {
                assert_eq!(k.find.matches.len(), 1);
                let right = k.diff.right.read(cx);
                assert!(right.find_bg.contains_key(&0), "match painted on line 0");
                assert_eq!(
                    right.find_current,
                    Some((0, 0..5)),
                    "current match outlined"
                );
                assert!(!right.word_bg.is_empty(), "diff word tint kept");
                // Focus the base pane → ⌘R there is find-only, and the old pane's
                // highlights are cleared.
                let left_focus = k.diff.left.read(cx).focus_handle.clone();
                w.focus(&left_focus);
                k.open_find(FindHost::Main, true, w, cx);
                assert_eq!(k.find.target.as_ref(), Some(&k.diff.left));
                assert!(!k.find.replace, "read-only pane → find only");
                assert!(k.diff.right.read(cx).find_bg.is_empty());
            })
            .unwrap();

        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(dir.join("b.txt"), "one\nTWO\ntwo\n").unwrap();
        handle
            .update(cx, |k, _w, cx| {
                k.open_compare(PathBuf::from("a.txt"), PathBuf::from("b.txt"), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, w, cx| {
                k.open_find(FindHost::Modal(ModalKind::Compare), false, w, cx);
                assert_eq!(k.find.target.as_ref(), Some(&k.compare.right));
                set_query(k, "two", cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert_eq!(k.find.matches.len(), 2, "case-insensitive: TWO + two");
                assert!(
                    !k.find_shown(FindHost::Main),
                    "the bar lives in the Compare window"
                );
                k.close_modal_window(ModalKind::Compare, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert!(!k.find.open, "closing the host window closes its find bar");
                assert!(k.compare.right.read(cx).find_bg.is_empty());
            })
            .unwrap();
    }

    /// A real Tab in the find bar hops Find ⇄ Replace — it must beat the editor's Tab
    /// binding, which in a single-line input falls through to typing a literal tab.
    #[gpui::test]
    fn tab_moves_between_find_and_replace(cx: &mut TestAppContext) {
        cx.update(|cx| apply_keymap(cx, &Keymap::default()));
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, w, cx| {
                k.open_file(PathBuf::from("app.tsx"), cx);
                k.open_find(FindHost::Main, true, w, cx);
            })
            .unwrap();
        cx.run_until_parked();
        let press = |cx: &mut TestAppContext, key: &str| {
            cx.update_window(handle.into(), |_, w, cx| {
                w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
            })
            .unwrap();
            cx.run_until_parked();
        };
        let focused = |cx: &mut TestAppContext| {
            handle
                .update(cx, |k, w, cx| {
                    assert_eq!(k.find.query.read(cx).text(), "", "Tab types nothing");
                    k.find.replace_query.read(cx).focus_handle.is_focused(w)
                })
                .unwrap()
        };
        press(cx, "tab");
        assert!(focused(cx), "Tab: Find → Replace");
        press(cx, "shift-tab");
        assert!(!focused(cx), "⇧Tab: Replace → Find");
    }

    /// ⌘-click import navigation (issue #26): a link resolved against the
    /// project file list opens the target; unresolvable specifiers (packages)
    /// are a silent no-op.
    #[gpui::test]
    fn cmd_click_import_opens_the_target_file(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        std::fs::write(dir.join("lib.ts"), "export const a = 1;\n").unwrap();
        std::fs::write(dir.join("main.ts"), "import { a } from './lib';\n").unwrap();
        handle.update(cx, |k, _w, cx| k.refresh(cx)).unwrap();
        cx.run_until_parked(); // let the file-list snapshot land
        handle
            .update(cx, |k, _w, cx| {
                k.open_file(PathBuf::from("main.ts"), cx);
                // Lang set explicitly — must not depend on the machine's installed packs.
                k.browse.editor.update(cx, |e, cx| {
                    e.set_link_navigation(true, cx);
                    e.set_content("import { a } from './lib';\n".into(), Lang::Ts, cx);
                });
                let links = highlight::import_links("import { a } from './lib';\n", Lang::Ts);
                assert_eq!(links.len(), 1);
                k.open_import_link(links[0].clone(), cx);
                assert_eq!(
                    k.browse.open_path,
                    Some(PathBuf::from("lib.ts")),
                    "relative TS import resolves + opens"
                );
                // A bare specifier is an npm package — no-op.
                let npm = highlight::import_links("import r from 'react';\n", Lang::Ts);
                k.open_import_link(npm[0].clone(), cx);
                assert_eq!(k.browse.open_path, Some(PathBuf::from("lib.ts")));
            })
            .unwrap();
    }

    /// ⌘-click on a USE of an imported symbol jumps THROUGH the import: opens
    /// the target file and lands the selection on the definition. The pack for
    /// the target must be installed (effective lang drives the definition scan).
    #[gpui::test]
    fn cmd_click_symbol_jumps_to_its_definition(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let lib = "const pad = 1;\nexport const answer = 42;\n";
        std::fs::write(dir.join("lib.ts"), lib).unwrap();
        std::fs::write(
            dir.join("main.ts"),
            "import { answer } from './lib';\nconsole.log(answer);\n",
        )
        .unwrap();
        handle.update(cx, |k, _w, cx| k.refresh(cx)).unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                k.plugins.install("typescript"); // effective_lang must see Ts for lib.ts
                k.open_file(PathBuf::from("main.ts"), cx);
                let src = "import { answer } from './lib';\nconsole.log(answer);\n";
                k.browse.editor.update(cx, |e, cx| {
                    e.set_link_navigation(true, cx);
                    e.set_content(src.into(), Lang::Ts, cx);
                });
                let binds = highlight::import_bindings(src, Lang::Ts);
                let (name, link) = binds[0].clone();
                assert_eq!(name, "answer");
                k.open_import_symbol(link, name, cx);
                assert_eq!(k.browse.open_path, Some(PathBuf::from("lib.ts")));
                let sel = k.browse.editor.read(cx).selection();
                assert_eq!(&lib[sel], "answer", "selection lands on the definition");
            })
            .unwrap();
    }

    /// ⌘-click on a METHOD of an imported class resolves through the
    /// external-defs index: the imported file's definitions are indexed in the
    /// background, and clicking the method name opens that file at the method.
    #[gpui::test]
    fn cmd_click_method_resolves_via_imported_file(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let lib = "export class Cat {\n  meow() { return 1; }\n}\n";
        std::fs::write(dir.join("lib.ts"), lib).unwrap();
        let main = "import { Cat } from './lib';\nnew Cat().meow();\n";
        std::fs::write(dir.join("main.ts"), main).unwrap();
        handle.update(cx, |k, _w, cx| k.refresh(cx)).unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                k.plugins.install("typescript");
                k.open_file(PathBuf::from("main.ts"), cx);
                k.browse.editor.update(cx, |e, cx| {
                    e.set_link_navigation(true, cx);
                });
                // open_file may have skipped the index (pack installed just
                // now) — force a fresh compute with links enabled.
                k.browse.ext_defs_targets.clear();
                k.refresh_external_defs(cx);
            })
            .unwrap();
        cx.run_until_parked(); // background index lands
        handle
            .update(cx, |k, _w, cx| {
                // The editor's external index must now know `meow` → lib.ts.
                let (path, range) = k
                    .browse
                    .editor
                    .read(cx)
                    .external_def_for("meow")
                    .expect("method of the imported class is indexed");
                assert_eq!(path, PathBuf::from("lib.ts"));
                k.open_definition_at(path, range, cx);
                assert_eq!(k.browse.open_path, Some(PathBuf::from("lib.ts")));
                let sel = k.browse.editor.read(cx).selection();
                assert_eq!(&lib[sel], "meow", "selection lands on the method");
            })
            .unwrap();
    }

    /// ⌘⌥←/⌘⌥→ file navigation: visits record, back/forward walk them without
    /// recording, and opening a new file after going back discards the forward
    /// branch.
    #[gpui::test]
    fn nav_back_and_forward_walk_the_visit_history(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        for n in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.join(n), n).unwrap();
        }
        handle.update(cx, |k, _w, cx| k.refresh(cx)).unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                for n in ["a.txt", "b.txt", "c.txt"] {
                    k.open_file(PathBuf::from(n), cx);
                }
                k.nav_back(cx);
                assert_eq!(k.browse.open_path, Some(PathBuf::from("b.txt")));
                k.nav_back(cx);
                assert_eq!(k.browse.open_path, Some(PathBuf::from("a.txt")));
                k.nav_back(cx); // start of history — no-op
                assert_eq!(k.browse.open_path, Some(PathBuf::from("a.txt")));
                k.nav_forward(cx);
                assert_eq!(k.browse.open_path, Some(PathBuf::from("b.txt")));
                // New open from the middle discards the forward branch (c.txt).
                k.open_file(PathBuf::from("app.tsx"), cx);
                k.nav_forward(cx); // nothing forward anymore
                assert_eq!(k.browse.open_path, Some(PathBuf::from("app.tsx")));
                k.nav_back(cx);
                assert_eq!(k.browse.open_path, Some(PathBuf::from("b.txt")));
                assert_eq!(k.browse.nav_history.len(), 3, "a, b, app.tsx (c discarded)");
            })
            .unwrap();
    }

    /// Window-refocus reload: a file changed on disk by an external tool must land in the
    /// open editor when `reload_external` runs (the activation observer's callback), as
    /// long as the buffer has no unsaved edits.
    #[gpui::test]
    fn reload_external_picks_up_disk_changes(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.open_file(PathBuf::from("app.tsx"), cx);
                assert_eq!(k.browse.editor.read(cx).text(), "const a = 2;\n");
            })
            .unwrap();
        cx.run_until_parked();
        // Simulate an external editor rewriting the file while Kyde is in the background.
        std::fs::write(dir.join("app.tsx"), "const a = 99; // external\n").unwrap();
        handle
            .update(cx, |k, _w, cx| k.reload_external(cx))
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert_eq!(
                    k.browse.editor.read(cx).text(),
                    "const a = 99; // external\n",
                    "refocus must reload the externally-changed file"
                );
            })
            .unwrap();
    }

    /// A huge changed file (a stray multi-GB log) is never read into the Commit view's
    /// diff: selecting it shows a note, and its pane can't autosave over the file.
    #[gpui::test]
    fn commit_view_does_not_diff_a_huge_file(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        // Sparse: past the limit without writing the bytes.
        let log = std::fs::File::create(dir.join("huge.log")).unwrap();
        log.set_len(21 << 20).unwrap();
        handle.update(cx, |k, _w, cx| k.refresh(cx)).unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                k.enter_commit(cx);
                let i = k.files.iter().position(|f| f.path.ends_with("huge.log"));
                k.select_with(i.expect("huge.log is a change"), Some(cx));
                assert!(k.diff.right.read(cx).text().starts_with("File too large"));
                assert!(k.diff.path.is_none(), "autosave stays off");
            })
            .unwrap();
    }

    /// Window-refocus reload, Commit view: the side-by-side panes show a file's working
    /// copy, and `refresh` deliberately never touches the pane editors (cx=None re-select)
    /// — so an explicit refocus must reload them, or external edits stay invisible (and an
    /// editable stale right pane could then clobber them on the next keystroke).
    #[gpui::test]
    fn reload_external_refreshes_commit_diff_panes(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.enter_commit(cx);
                // Select the modified file WITH a context so the panes actually load.
                let i = k
                    .files
                    .iter()
                    .position(|f| f.path.ends_with("app.tsx"))
                    .expect("app.tsx is a change");
                k.select_with(i, Some(cx));
                assert_eq!(k.diff.right.read(cx).text(), "const a = 2;\n");
            })
            .unwrap();
        cx.run_until_parked();
        // External tool rewrites the file while Kyde is in the background.
        std::fs::write(dir.join("app.tsx"), "const a = 7; // external\n").unwrap();
        handle
            .update(cx, |k, _w, cx| k.reload_external(cx))
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert_eq!(
                    k.diff.right.read(cx).text(),
                    "const a = 7; // external\n",
                    "refocus must reload the commit view's working pane"
                );
            })
            .unwrap();
    }

    /// Refocus with a clean tree while a history diff is open (#39): the empty-status
    /// refresh must not clear the shared diff panes back to "Select a file".
    #[gpui::test]
    fn reload_external_keeps_history_diff_open(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        // Clean tree + 2 commits.
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "second"]);
        handle
            .update(cx, |k, _w, cx| {
                k.history.compare = CompareMode::Before;
                k.enter_history(cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(k.diff.current.is_some(), "sanity: history diff loaded");
                assert_eq!(k.history.file_selected, Some(0));
            })
            .unwrap();
        // Refocus = the activation observer's callback.
        handle
            .update(cx, |k, _w, cx| k.reload_external(cx))
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(
                    k.diff.current.is_some(),
                    "refocus must not blank the open history diff"
                );
                assert!(k.diff.path.is_some());
                assert_eq!(k.history.file_selected, Some(0));
            })
            .unwrap();
    }

    /// Refocus with a dirty tree while a history diff is open: the refresh must not
    /// overwrite the committed diff model with the working-tree diff.
    #[gpui::test]
    fn reload_external_keeps_history_diff_model(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "second"]);
        std::fs::write(dir.join("app.tsx"), "const a = 3;\n").unwrap(); // dirty again
        handle
            .update(cx, |k, _w, cx| {
                k.history.compare = CompareMode::Before;
                k.enter_history(cx);
            })
            .unwrap();
        cx.run_until_parked();
        let new_side = |k: &Kyde| {
            k.diff
                .current
                .as_ref()
                .expect("history diff loaded")
                .new
                .join("\n")
        };
        handle
            .update(cx, |k, _w, _cx| {
                // Newest commit vs parent: the new side is the committed "a = 2".
                assert!(new_side(k).contains("const a = 2;"));
            })
            .unwrap();
        handle
            .update(cx, |k, _w, cx| k.reload_external(cx))
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(
                    new_side(k).contains("const a = 2;"),
                    "refocus overwrote the history diff with the working-tree diff: {:?}",
                    new_side(k)
                );
            })
            .unwrap();
    }

    /// Refocus in History "Local" compare: the right pane shows the working copy, so
    /// external edits must reload it (same never-clobber rules as the Commit pane).
    #[gpui::test]
    fn reload_external_refreshes_history_local_pane(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "second"]);
        std::fs::write(dir.join("app.tsx"), "const a = 3;\n").unwrap(); // dirty again
        handle
            .update(cx, |k, _w, cx| {
                k.history.compare = CompareMode::Local;
                k.enter_history(cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert_eq!(k.history.file_selected, Some(0), "sanity: file selected");
                assert_eq!(k.diff.right.read(cx).text(), "const a = 3;\n");
            })
            .unwrap();
        // External tool rewrites the file while Kyde is in the background.
        std::fs::write(dir.join("app.tsx"), "const a = 4;\n").unwrap();
        handle
            .update(cx, |k, _w, cx| k.reload_external(cx))
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert_eq!(
                    k.diff.right.read(cx).text(),
                    "const a = 4;\n",
                    "refocus must reload the history Local-compare working pane"
                );
                assert!(k.diff.current.is_some(), "the diff must stay open");
                assert_eq!(k.history.file_selected, Some(0));
            })
            .unwrap();
    }

    /// A diff whose language pack isn't installed offers the install banner — a Java change in
    /// History used to show as plain text with no hint why (#92). Installing re-highlights both
    /// diff panes in place, and the banner goes.
    #[gpui::test]
    fn diff_offers_a_missing_pack_and_installing_rehighlights_it(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle.update(cx, |k, _w, cx| k.refresh(cx)).unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                k.plugins.uninstall("typescript");
                k.enter_commit(cx);
                let i = k
                    .files
                    .iter()
                    .position(|f| f.path == std::path::Path::new("app.tsx"))
                    .unwrap();
                k.select_with(i, Some(cx));
                assert_eq!(k.diff_pending_pack().map(|p| p.id), Some("typescript"));
                assert_eq!(k.diff.right.read(cx).lang, Lang::PlainText);

                // The banner's Install, minus the save into the developer's real config.
                k.plugins.install("typescript");
                k.rehighlight_for(Lang::Tsx, cx);
                assert!(
                    k.diff_pending_pack().is_none(),
                    "banner gone once installed"
                );
                assert_eq!(k.diff.left.read(cx).lang, Lang::Tsx);
                assert_eq!(k.diff.right.read(cx).lang, Lang::Tsx);
            })
            .unwrap();
    }

    /// Settings → Keymap: recording a shortcut rebinds the action (taking the key from the
    /// action that had it, with a note saying so), a bare key is refused with recording left
    /// on, and a confirmed "Reset to `WebStorm` / `IntelliJ`" puts every default back.
    #[gpui::test]
    fn keymap_editor_records_rebinds_and_resets(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, w, cx| {
                k.choose_preset(Preset::WebStorm, cx);
                k.start_key_recording("push", w, cx);
                // ⌘⇧O on macOS, Ctrl+Shift+O elsewhere: either way the keymap writes `cmd`.
                k.record_keystroke(&gpui::Keystroke::parse("secondary-shift-o").unwrap(), cx);
                assert_eq!(k.keymap.key_for("push").as_deref(), Some("cmd-shift-o"));
                assert_eq!(k.keymap.key_for("go_to_file"), None);
                let moved = if cfg!(target_os = "macos") {
                    "⌘⇧O moved from Go to File"
                } else {
                    "Ctrl+Shift+O moved from Go to File"
                };
                assert_eq!(k.keymap_editor.note.as_deref(), Some(moved));
                assert_eq!(k.keymap_editor.recording, None);

                k.start_key_recording("pull", w, cx);
                k.record_keystroke(&gpui::Keystroke::parse("p").unwrap(), cx);
                assert_eq!(k.keymap_editor.recording, Some("pull"), "bare key refused");
                assert_eq!(k.keymap.key_for("pull").as_deref(), Some("cmd-t"));
                if !cfg!(target_os = "macos") {
                    // Super belongs to the desktop off macOS: Super+Shift+O is a bare key.
                    k.record_keystroke(&gpui::Keystroke::parse("super-shift-o").unwrap(), cx);
                    assert_eq!(k.keymap_editor.recording, Some("pull"), "Super refused");
                    assert_eq!(k.keymap.key_for("pull").as_deref(), Some("cmd-t"));
                }

                k.stop_key_recording();
                k.request_preset_reset(Preset::WebStorm, cx);
                assert_eq!(
                    k.keymap.key_for("push").as_deref(),
                    Some("cmd-shift-o"),
                    "nothing changes until the reset is confirmed"
                );
                k.confirm_preset_reset(cx);
                assert_eq!(
                    k.keymap.key_for("go_to_file").as_deref(),
                    Some("cmd-shift-o")
                );
                assert_eq!(k.keymap.key_for("push").as_deref(), Some("cmd-shift-k"));
            })
            .unwrap();
    }

    /// History branches sidebar (#92): branches load off the UI thread when the view opens,
    /// `/` folders start expanded, and a folder the user collapsed stays collapsed on reload.
    #[gpui::test]
    fn history_branches_sidebar_loads_and_remembers_collapse(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        git(&dir, &["branch", "feature/greeting"]);
        handle.update(cx, |k, _w, cx| k.enter_history(cx)).unwrap();
        cx.run_until_parked();
        let folder = "sec:local/feature".to_string();
        handle
            .update(cx, |k, _w, cx| {
                assert!(k.history.locals.iter().any(|b| b == "feature/greeting"));
                assert!(k.history.branches_expanded.contains(&folder));
                k.toggle_history_branch_folder(folder.clone(), cx);
                k.enter_history(cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(
                    !k.history.branches_expanded.contains(&folder),
                    "a collapsed folder must stay collapsed when the branches reload"
                );
                assert!(k.history.branches_expanded.contains("sec:local"));
            })
            .unwrap();
    }

    /// Right-click a file → Git History (#226): offered by the editor and its tab; picking it
    /// opens History on the file's commits followed back across a rename, and a commit from
    /// before the rename shows the file's diff under its old name (the rename's own, too).
    #[gpui::test]
    fn git_history_from_the_editor_follows_renames(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        git(&dir, &["commit", "-qam", "second"]);
        git(&dir, &["mv", "app.tsx", "main.tsx"]);
        git(&dir, &["commit", "-qm", "rename"]);
        std::fs::write(dir.join("main.tsx"), "const a = 3;\n").unwrap();
        git(&dir, &["commit", "-qam", "third"]);
        let main = PathBuf::from("main.tsx");
        let git_history = |k: &Kyde| {
            k.context_menu.as_ref().and_then(|m| {
                m.entries.iter().position(
                    |e| matches!(e, MenuEntry::Item { label, .. } if label.as_ref() == "Git History"),
                )
            })
        };
        handle
            .update(cx, |k, w, cx| {
                k.open_file(main.clone(), cx);
                k.open_menu(gpui::point(px(0.0), px(0.0)), MenuTarget::Tab(0), cx);
                assert!(git_history(k).is_some(), "the tab menu offers Git History");
                let target = MenuTarget::EditorGit(main.clone(), false, false, false);
                k.open_menu(gpui::point(px(0.0), px(0.0)), target, cx);
                k.history.compare = CompareMode::Before;
                let hl = git_history(k);
                assert!(hl.is_some(), "the editor menu offers Git History");
                if let Some(m) = k.context_menu.as_mut() {
                    m.hl = hl;
                }
                k.menu_confirm(&MenuConfirm, w, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert!(k.mode == Mode::History);
                assert_eq!(k.history.path.as_ref(), Some(&main));
                let subjects: Vec<&str> = k
                    .history
                    .commits
                    .iter()
                    .map(|c| c.subject.as_str())
                    .collect();
                assert_eq!(subjects, ["third", "rename", "second", "init"]);
                let sides = |k: &Kyde, cx: &App| {
                    (
                        k.diff.left.read(cx).text().to_string(),
                        k.diff.right.read(cx).text().to_string(),
                    )
                };
                k.select_history_commit(2, cx);
                assert_eq!(
                    k.history.files.first().map(|f| f.path.clone()),
                    Some("app.tsx".into())
                );
                assert_eq!(
                    sides(k, cx),
                    ("const a = 1;\n".into(), "const a = 2;\n".into())
                );
                k.select_history_commit(1, cx);
                assert_eq!(
                    sides(k, cx),
                    ("const a = 2;\n".into(), "const a = 2;\n".into())
                );
            })
            .unwrap();
    }

    /// Push tree (#92): a refresh with the same files keeps the user's folder collapses; a
    /// changed file set rebuilds the tree fully expanded.
    #[test]
    fn push_tree_keeps_collapses_until_files_change() {
        let f = |p: &str| ChangedFile {
            path: PathBuf::from(p),
            old_path: None,
            status: FileStatus::Modified,
        };
        let src = std::path::Path::new("src");
        let mut s = SyncState::new();
        s.set_push_files(vec![f("src/a.rs"), f("src/b/c.rs")]);
        assert!(s.push_expanded.contains(src));
        s.push_expanded.remove(src);
        s.set_push_files(vec![f("src/a.rs"), f("src/b/c.rs")]);
        assert!(
            !s.push_expanded.contains(src),
            "a refresh must not re-expand"
        );
        s.set_push_files(vec![f("src/a.rs")]);
        assert!(s.push_expanded.contains(src));
    }

    /// Autosave state machine: a dirty editor buffer flushes to disk, the buffer is marked
    /// clean, and the changed-files list optimistically shows the file as Modified before
    /// the debounced `git status` lands (so tree/tab colors react instantly).
    #[gpui::test]
    fn autosave_flushes_to_disk_and_marks_modified(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.open_file(PathBuf::from("app.tsx"), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                // Simulate a real edit: new buffer content + the dirty flag a keystroke sets.
                k.browse.editor.update(cx, |e, cx| {
                    e.set_content("const a = 3;\n".into(), Lang::PlainText, cx);
                    e.dirty = true;
                });
                k.autosave(cx);
                assert!(
                    !k.browse.editor.read(cx).dirty,
                    "a successful autosave marks the buffer clean"
                );
                assert!(
                    k.files.iter().any(|f| f.path.ends_with("app.tsx")
                        && f.status == kyde_git::FileStatus::Modified),
                    "autosave optimistically lists the file as Modified"
                );
            })
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("app.tsx")).unwrap(),
            "const a = 3;\n",
            "the edit must reach disk"
        );
    }

    /// Clicking "Rollback" in the rollback window must discard the changes AND close the
    /// window (the close is deferred because it fires from inside that window's own button).
    #[gpui::test]
    fn rollback_action_closes_window(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| k.open_rollback_path(PathBuf::new(), cx))
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| assert!(k.rollback_win.is_some()))
            .unwrap();
        // Simulate the Rollback button, with "delete local copies" UNticked — the untracked
        // file must survive on disk (the pre-checked default is covered by
        // `rollback_deletes_newly_added_files`).
        handle
            .update(cx, |k, _w, cx| {
                k.rollback_delete_added = false;
                k.do_rollback(cx);
            })
            .unwrap();
        cx.run_until_parked(); // let the deferred remove_window run
        handle
            .update(cx, |k, _w, _cx| {
                assert!(k.rollback_win.is_none(), "Rollback should close its window");
                // The modified file was discarded (untracked new.txt survives without "delete").
                assert!(
                    !k.files.iter().any(|f| f.path.ends_with("app.tsx")),
                    "the modified file should have been rolled back"
                );
            })
            .unwrap();
    }

    /// Rolling back a newly `git add`ed file must actually remove it (issue #59): the
    /// delete-local-copies toggle is pre-checked, so the default rollback unstages the
    /// Added file AND deletes it — instead of leaving it untracked (same green, still in
    /// the changes list) which read as "rollback did nothing".
    #[gpui::test]
    fn rollback_deletes_newly_added_files(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        // Stage the new file so it shows as Added, and pick up the new status.
        git(&dir, &["add", "new.txt"]);
        handle.update(cx, |k, _w, cx| k.refresh(cx)).unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert!(
                    k.files
                        .iter()
                        .any(|f| f.path.ends_with("new.txt") && f.status == FileStatus::Added),
                    "staged new file should be Added"
                );
                k.open_rollback_path(PathBuf::from("new.txt"), cx);
                assert!(
                    k.rollback_delete_added,
                    "delete-local-copies defaults to checked"
                );
                k.do_rollback(cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(
                    !dir.join("new.txt").exists(),
                    "the added file is deleted from disk"
                );
                assert!(
                    !k.files.iter().any(|f| f.path.ends_with("new.txt")),
                    "the added file left the changes list"
                );
            })
            .unwrap();
    }

    /// A folder (or project-root) scope shows every file's events under it, and the
    /// selected row's own file drives the diff/restore target.
    #[gpui::test]
    fn local_history_folder_scope_lists_files_under_it(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        handle
            .update(cx, |k, _w, cx| {
                lh_test_store(k, &dir);
                let store = k.lh.store.clone().unwrap();
                {
                    use kyde_local_history::EventKind;
                    let mut s = store.lock().unwrap();
                    s.record(
                        std::path::Path::new("app.tsx"),
                        "root",
                        EventKind::Change,
                        None,
                        1_000,
                    )
                    .unwrap();
                    s.record(
                        std::path::Path::new("sub/lib.rs"),
                        "nested",
                        EventKind::Change,
                        None,
                        2_000,
                    )
                    .unwrap();
                }
                // Folder scope: only the file under `sub` shows.
                k.lh.path = Some(PathBuf::from("sub"));
                k.lh.selected = 0;
                k.lh_reload(cx);
                assert_eq!(k.lh.events.len(), 1);
                assert_eq!(k.lh.events[0].path, PathBuf::from("sub/lib.rs"));
                // Project-root scope: everything shows, newest first.
                k.lh.path = Some(PathBuf::new());
                k.lh_reload(cx);
                assert_eq!(k.lh.events.len(), 2);
                assert_eq!(k.lh.events[0].path, PathBuf::from("sub/lib.rs"));
                assert_eq!(k.lh.events[1].path, PathBuf::from("app.tsx"));
            })
            .unwrap();
    }

    /// The Local History changed-files panel + reverts under Model B ("this change &
    /// later"): selecting a change lists every file it (or a later change) touched vs the
    /// state before it; a file whose selected change is an EDIT reverts to the pre-edit
    /// content, one whose selected change is its CREATION reverts by DELETION; folder and
    /// timeline reverts do the same over their scope; a file changed BACK drops out of the
    /// panel; a recorded-but-never-on-disk file (both sides empty) is never listed; and
    /// every revert records a recoverable "Before revert" label.
    #[gpui::test]
    fn local_history_changed_panel_and_reverts(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("app.tsx"), "now-a\n").unwrap();
        std::fs::write(dir.join("sub/lib.rs"), "now-l\n").unwrap();
        std::fs::write(dir.join("new.txt"), "n1\n").unwrap();
        std::fs::write(dir.join("empty.txt"), "").unwrap();
        // ghost.txt is recorded below but never written to disk.
        handle
            .update(cx, |k, _w, cx| {
                lh_test_store(k, &dir);
                {
                    use kyde_local_history::EventKind;
                    let store = k.lh.store.clone().unwrap();
                    let mut s = store.lock().unwrap();
                    let rec = |s: &mut kyde_local_history::Store, p: &str, c: &str, ts: u64| {
                        s.record(std::path::Path::new(p), c, EventKind::Change, None, ts)
                            .unwrap();
                    };
                    rec(&mut s, "app.tsx", "a1\n", 1_000); // app created
                    rec(&mut s, "ghost.txt", "", 1_500); // empty, never on disk
                    rec(&mut s, "sub/lib.rs", "l1\n", 2_000); // lib created
                    rec(&mut s, "app.tsx", "a2\n", 3_000); // app edited
                    rec(&mut s, "sub/lib.rs", "l2\n", 4_000); // lib edited
                    rec(&mut s, "new.txt", "n1\n", 5_000); // new created, unchanged since
                    rec(&mut s, "empty.txt", "", 6_000); // empty created
                }
                k.lh.path = Some(PathBuf::new()); // whole-project scope
                k.lh.selected = 0;
                k.lh_reload(cx);
                assert_eq!(k.lh.events.len(), 7);
                let row = |k: &Kyde, p: &str, ts: u64| {
                    k.lh.events
                        .iter()
                        .position(|e| e.path == std::path::Path::new(p) && e.ts_ms == ts)
                        .unwrap()
                };

                // (1) Select app's CREATION (the oldest change) → undo everything from
                // here on: every file that exists now is listed, ghost.txt (recorded
                // empty, never on disk — both sides empty) is NOT.
                k.lh_select(row(k, "app.tsx", 1_000), cx);
                assert_eq!(
                    k.lh.files,
                    vec![
                        PathBuf::from("app.tsx"),
                        PathBuf::from("empty.txt"),
                        PathBuf::from("new.txt"),
                        PathBuf::from("sub/lib.rs"),
                    ]
                );

                // (2) Folder revert restores CONTENT when the selected change is an EDIT
                // (the file had a prior state). Select lib's edit (l1→l2); reverting "sub"
                // undoes it → l1.
                std::fs::write(dir.join("sub/lib.rs"), "zz\n").unwrap();
                k.lh_select(row(k, "sub/lib.rs", 4_000), cx);
                k.lh_revert_path(PathBuf::from("sub"), cx);
                assert_eq!(
                    std::fs::read_to_string(dir.join("sub/lib.rs")).unwrap(),
                    "l1\n",
                    "undoing an edit restores the pre-edit content"
                );

                // (3) File revert DELETES when the selected change is the file's CREATION.
                // Select new.txt's creation; reverting removes it (recoverable via label).
                k.lh_select(row(k, "new.txt", 5_000), cx);
                assert!(k.lh_has_base_under(std::path::Path::new("new.txt")));
                k.lh_revert_path(PathBuf::from("new.txt"), cx);
                assert!(
                    !dir.join("new.txt").exists(),
                    "undoing a creation deletes the file"
                );
                {
                    let store = k.lh.store.clone().unwrap();
                    let s = store.lock().unwrap();
                    let ev = s.events_for(std::path::Path::new("new.txt"));
                    assert_eq!(ev[0].label.as_deref(), Some("Before revert"));
                    assert_eq!(
                        s.content(&ev[0].hash).unwrap(),
                        "n1\n",
                        "pre-delete content is recoverable"
                    );
                }

                // (4) File revert restores CONTENT on an edit; the timeline immediately
                // shows the "Before revert" marker.
                std::fs::write(dir.join("app.tsx"), "zz\n").unwrap();
                k.lh_select(row(k, "app.tsx", 3_000), cx);
                k.lh_revert_path(PathBuf::from("app.tsx"), cx);
                assert_eq!(
                    std::fs::read_to_string(dir.join("app.tsx")).unwrap(),
                    "a1\n"
                );
                use kyde_local_history::EventKind;
                assert_eq!(k.lh.events[0].kind, EventKind::Label);
                assert_eq!(k.lh.events[0].label.as_deref(), Some("Before revert"));
                assert_eq!(k.lh.events[0].path, PathBuf::from("app.tsx"));

                // (5) app.tsx is now a1 = its state before the a2 edit (changed BACK), so
                // at that edit's row it drops out of the panel — "No differences" is noise.
                k.lh_select(row(k, "app.tsx", 3_000), cx);
                assert!(
                    !k.lh.files.contains(&PathBuf::from("app.tsx")),
                    "a file reverted to its pre-change state leaves the panel"
                );

                // (6) Timeline "Revert This Change and After" at lib's CREATION: deletes
                // lib (created here) and empty.txt (created later); labels every target.
                std::fs::write(dir.join("sub/lib.rs"), "l1\n").unwrap(); // restore fixture
                k.lh_select(row(k, "sub/lib.rs", 2_000), cx);
                k.lh_revert_since(cx);
                assert!(
                    !dir.join("sub/lib.rs").exists(),
                    "revert-since deletes files created at this change or later"
                );
                assert!(
                    !dir.join("empty.txt").exists(),
                    "an empty created file is deleted too — existence is the change"
                );
                let labels =
                    k.lh.events
                        .iter()
                        .filter(|e| e.label.as_deref() == Some("Before revert"))
                        .count();
                assert!(labels >= 4, "every revert target got a label, got {labels}");
            })
            .unwrap();
        cx.run_until_parked();
    }

    /// Model B ("this change & later"): selecting a file's OWN creation event lists it as a
    /// change and reverts by DELETING it — even for an EMPTY new file (the user's `abc.txt`
    /// case that used to show a confusing "0 files / No differences"). The pre-revert state
    /// is labeled first, so it stays recoverable. The virtual "Start of history" row does
    /// the same (base `None` for everything).
    #[gpui::test]
    fn local_history_creation_event_lists_and_reverts_by_deletion(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                lh_test_store(k, &dir);
                {
                    use kyde_local_history::EventKind;
                    let store = k.lh.store.clone().unwrap();
                    let mut s = store.lock().unwrap();
                    s.record(
                        std::path::Path::new("solo.txt"),
                        "",
                        EventKind::Label,
                        Some("Created".into()),
                        1_000,
                    )
                    .unwrap();
                }
                std::fs::write(dir.join("solo.txt"), "").unwrap();
                k.lh.path = Some(PathBuf::from("solo.txt"));
                k.lh.selected = 0;
                k.lh.file_selected = None;
                k.lh_reload(cx);
                assert_eq!(k.lh.events.len(), 1);
                // The creation event itself now lists the file — it went from not-existing
                // to existing, which IS the change (even though empty). The old model
                // showed "0 files / No differences" here; this is the fix.
                assert_eq!(k.lh.files, vec![PathBuf::from("solo.txt")]);
                assert!(k.lh_has_base_under(std::path::Path::new("solo.txt")));
                // Reverting the creation deletes the file (undo "this change and after").
                k.lh_revert_since(cx);
                assert!(
                    !dir.join("solo.txt").exists(),
                    "undoing the creation deletes the file"
                );
                // Recoverable: the pre-revert (empty) content was labeled first.
                let store = k.lh.store.clone().unwrap();
                let s = store.lock().unwrap();
                let ev = s.events_for(std::path::Path::new("solo.txt"));
                assert_eq!(ev[0].label.as_deref(), Some("Before revert"));
            })
            .unwrap();
        cx.run_until_parked();
    }

    /// Delete → re-create reads as a deletion then an ADDITION, not one long edit: the
    /// tombstone (`EventKind::Deleted`) makes the re-creation diff against "did not exist"
    /// (so it's listed/added), and reverting the DELETION row undoes the deletion (restores
    /// the pre-delete content).
    #[gpui::test]
    fn local_history_delete_then_recreate_reads_as_deletion_then_addition(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                lh_test_store(k, &dir);
                {
                    use kyde_local_history::EventKind;
                    let store = k.lh.store.clone().unwrap();
                    let mut s = store.lock().unwrap();
                    let p = std::path::Path::new("note.txt");
                    s.record(p, "v1\n", EventKind::Change, None, 1_000).unwrap();
                    s.record_deletion(p, 2_000).unwrap();
                    s.record(p, "v2\n", EventKind::External, None, 3_000)
                        .unwrap();
                }
                std::fs::write(dir.join("note.txt"), "v2\n").unwrap(); // currently re-created
                k.lh.path = Some(PathBuf::from("note.txt"));
                k.lh.selected = 0;
                k.lh.file_selected = None;
                k.lh_reload(cx);
                use kyde_local_history::EventKind;
                assert_eq!(k.lh.events.len(), 3);
                assert_eq!(
                    k.lh.events[0].kind,
                    EventKind::External,
                    "row 0 = re-creation"
                );
                assert_eq!(k.lh.events[1].kind, EventKind::Deleted, "row 1 = deletion");
                // The re-creation is listed as a change (added back) — its "before" is the
                // deletion tombstone, i.e. "did not exist".
                assert_eq!(k.lh.files, vec![PathBuf::from("note.txt")]);
                // Select the deletion row: the file is listed, and undoing the deletion
                // restores the pre-delete content.
                let del =
                    k.lh.events
                        .iter()
                        .position(|e| e.kind == EventKind::Deleted)
                        .unwrap();
                k.lh_select(del, cx);
                assert_eq!(k.lh.files, vec![PathBuf::from("note.txt")]);
                k.lh_revert_to_selected(cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert_eq!(
                    std::fs::read_to_string(dir.join("note.txt")).unwrap(),
                    "v1\n",
                    "undoing the deletion restores the pre-delete content"
                );
                let _ = k;
            })
            .unwrap();
    }

    /// Clear Local History: the action opens a native confirmation window; confirming
    /// wipes the project's store (journal + blobs) and empties any open timeline.
    #[gpui::test]
    fn local_history_clear_confirms_and_wipes(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                lh_test_store(k, &dir);
                let store = k.lh.store.clone().unwrap();
                {
                    use kyde_local_history::EventKind;
                    let mut s = store.lock().unwrap();
                    s.record(
                        std::path::Path::new("app.tsx"),
                        "v1",
                        EventKind::Change,
                        None,
                        1_000,
                    )
                    .unwrap();
                }
                k.lh.path = Some(PathBuf::from("app.tsx"));
                k.lh_reload(cx);
                assert_eq!(k.lh.events.len(), 1);
                k.open_clear_local_history(cx);
            })
            .unwrap();
        cx.run_until_parked(); // the native window opens on a spawned task
        handle
            .update(cx, |k, _w, cx| {
                assert!(k.clear_lh_win.is_some(), "confirmation window opens");
                k.do_clear_local_history(cx);
                assert!(k.lh.events.is_empty(), "any open timeline empties");
                let store = k.lh.store.clone().unwrap();
                assert_eq!(store.lock().unwrap().event_count(), 0, "store wiped");
            })
            .unwrap();
    }

    /// Changelog window (issue #71): opening it spawns the native window; a fetch result
    /// populates the version list, selects the newest, and pushes its notes into the
    /// markdown pane; selecting an older release swaps the notes. A failed fetch keeps the
    /// window usable (error text + Retry), never a blank pane.
    #[gpui::test]
    fn changelog_lists_releases_and_shows_their_notes(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle.update(cx, |k, _w, cx| k.open_changelog(cx)).unwrap();
        cx.run_until_parked(); // the native window opens on a spawned task
        handle
            .update(cx, |k, _w, cx| {
                assert!(k.changelog_win.is_some(), "changelog window opens");
                let note = |v: &str, body: &str| update::ReleaseNote {
                    version: v.into(),
                    tag: format!("kyde-v{v}"),
                    title: format!("Kyde {v}"),
                    body: body.into(),
                    date: "2026-07-01".into(),
                    page_url: format!("https://example.com/{v}"),
                    prerelease: false,
                };
                k.set_changelog(
                    Ok(vec![note("2.5.0", "# new stuff"), note("2.4.0", "# old")]),
                    cx,
                );
                assert_eq!(k.changelog.notes.len(), 2);
                assert_eq!(k.changelog.selected, 0, "newest release shown first");
                assert!(k.changelog.error.is_none());
                assert_eq!(k.changelog.body.read(cx).source(), "# new stuff");

                k.select_changelog(1, cx);
                assert_eq!(k.changelog.body.read(cx).source(), "# old");

                // Fetch failure → an error to show, and the retry path is armed.
                k.set_changelog(Err("network is down".into()), cx);
                assert_eq!(k.changelog.error.as_deref(), Some("network is down"));
                assert!(!k.changelog.loading);
            })
            .unwrap();
    }

    /// A tracked file deleted from the working tree must leave the Browse tree (and so
    /// ⌘P): `git ls-files` still lists it, but showing a nonexistent file reads as a
    /// bug. The deletion itself still shows in the changed-files list.
    #[gpui::test]
    fn deleted_files_leave_the_browse_tree(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, _cx| {
                assert!(k.browse.all_files.contains(&PathBuf::from("app.tsx")));
            })
            .unwrap();
        std::fs::remove_file(dir.join("app.tsx")).unwrap();
        handle.update(cx, |k, _w, cx| k.refresh(cx)).unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(
                    !k.browse.all_files.contains(&PathBuf::from("app.tsx")),
                    "the deleted file left the Browse tree"
                );
                assert!(
                    k.files
                        .iter()
                        .any(|f| f.path.as_os_str() == "app.tsx"
                            && f.status == FileStatus::Deleted),
                    "the deletion still shows as a change"
                );
            })
            .unwrap();
    }

    /// The Delete confirmation dialog answers the keyboard: Enter = the primary
    /// (destructive) action, Escape = cancel — IDE default-button behavior.
    #[gpui::test]
    fn delete_dialog_enter_confirms_and_escape_cancels(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, w, cx| {
                // Escape cancels — the file survives.
                k.open_delete(dir.join("new.txt"), cx);
                assert!(k.delete_target.is_some());
                k.act_escape(&EscapeKey, w, cx);
                assert!(k.delete_target.is_none(), "Escape cancels the dialog");
                assert!(dir.join("new.txt").exists(), "cancel leaves the file");
                // Enter confirms — the file is deleted.
                k.open_delete(dir.join("new.txt"), cx);
                k.act_confirm(&ConfirmKey, w, cx);
                assert!(k.delete_target.is_none(), "confirm consumes the dialog");
                assert!(!dir.join("new.txt").exists(), "Enter deletes the file");
                // No dialog open → Enter is a no-op (doesn't panic, deletes nothing).
                k.act_confirm(&ConfirmKey, w, cx);
                assert!(dir.join("app.tsx").exists());
            })
            .unwrap();
    }

    /// Opening + rendering the Rollback native window must not panic. (It previously crashed
    /// via a re-entrant `Entity<Kyde>` update when opened during a Kyde update; it's now opened
    /// from a spawned task. This guards the window opens, renders its body, and is tracked.)
    #[gpui::test]
    fn opening_rollback_window_does_not_panic(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        // Root path = roll back all changes (boot leaves app.tsx + new.txt changed).
        handle
            .update(cx, |k, _w, cx| k.open_rollback_path(PathBuf::new(), cx))
            .unwrap();
        cx.run_until_parked(); // the window opens + renders on the spawned task
        handle
            .update(cx, |k, _w, _cx| {
                assert!(k.rollback_win.is_some(), "rollback window should be open");
            })
            .unwrap();
    }

    /// Point `k` at a private local-history store inside the smoke repo (never the real
    /// XDG data dir) with a fixed enabled config — tests must not depend on, or pollute,
    /// the developer's own history/config.
    fn lh_test_store(k: &mut Kyde, dir: &std::path::Path) {
        k.lh.cfg = kyde_config::history::HistoryCfg {
            enabled: true,
            retention_days: 7,
            throttle_secs: 1,
        };
        // Keep the store OUTSIDE the repo (like production, which roots it under XDG) —
        // a store inside the working tree would show up in `git status` as untracked and
        // the external-change scan would try to record the store into itself.
        let store_dir = std::env::temp_dir().join(format!(
            "kyde-lh-store-{}",
            dir.file_name().unwrap().to_string_lossy()
        ));
        let _ = std::fs::remove_dir_all(&store_dir);
        let store = kyde_local_history::Store::open(store_dir).unwrap();
        k.lh.store = Some(std::sync::Arc::new(std::sync::Mutex::new(store)));
        k.lh.store_root = k.repo_root.clone();
    }

    /// Local history (issue #7), the record pipeline: opening a file records its baseline;
    /// a save marks the path pending and the flush snapshots the on-disk state (deduped —
    /// an unchanged flush adds nothing); the Local History window opens for the file.
    #[gpui::test]
    fn local_history_records_opens_and_saves(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                lh_test_store(k, &dir);
                k.open_file(PathBuf::from("app.tsx"), cx);
            })
            .unwrap();
        cx.run_until_parked(); // the background baseline record lands
        handle
            .update(cx, |k, _w, cx| {
                let store = k.lh.store.clone().unwrap();
                {
                    let s = store.lock().unwrap();
                    let ev = s.events_for(std::path::Path::new("app.tsx"));
                    assert_eq!(ev.len(), 1, "opening records the baseline once");
                    assert_eq!(s.content(&ev[0].hash).unwrap(), "const a = 2;\n");
                }
                // A save: the file changes on disk, the save path marks it pending…
                std::fs::write(dir.join("app.tsx"), "const a = 3;\n").unwrap();
                k.lh_note_save(std::path::Path::new("app.tsx"), cx);
                assert!(k.lh.pending.contains(std::path::Path::new("app.tsx")));
                // …and the flush snapshots the final on-disk state.
                k.lh_flush(cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                let store = k.lh.store.clone().unwrap();
                {
                    let s = store.lock().unwrap();
                    let ev = s.events_for(std::path::Path::new("app.tsx"));
                    assert_eq!(ev.len(), 2, "the save burst flushed one snapshot");
                    assert_eq!(s.content(&ev[0].hash).unwrap(), "const a = 3;\n");
                }
                // Re-opening the unchanged file records nothing (content dedup).
                k.open_file(PathBuf::from("app.tsx"), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                let store = k.lh.store.clone().unwrap();
                assert_eq!(
                    store.lock().unwrap().event_count(),
                    2,
                    "unchanged reopen adds no event"
                );
                // The window opens for the file.
                k.open_local_history(PathBuf::from("app.tsx"), cx);
            })
            .unwrap();
        cx.run_until_parked(); // the native window opens on a spawned task
        handle
            .update(cx, |k, _w, _cx| {
                assert!(k.local_history_win.is_some(), "Local History window opens");
                assert_eq!(k.lh.events.len(), 2, "the timeline shows both snapshots");
            })
            .unwrap();
    }

    /// External-change recording (the whole point of this fix): a file changed OUTSIDE
    /// Kyde — written straight to disk, never saved through the editor, never re-opened in
    /// Browse — still lands in local history. `apply_snapshot` runs `lh_scan_external` over
    /// the git-changed files on every refresh; here we drive that scan directly (a real
    /// refresh's debounce/watcher timing is exercised elsewhere) to check it records a
    /// baseline on first sight and an `External` snapshot when the disk later moves.
    #[gpui::test]
    fn local_history_records_external_changes_on_refresh(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                lh_test_store(k, &dir);
                // boot's refresh already populated the changed-files list (app.tsx
                // modified, new.txt untracked) — scan it into the fresh store.
                assert!(
                    !k.files.is_empty(),
                    "boot left the changed-files list ready"
                );
                k.lh_scan_external(cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                {
                    let store = k.lh.store.clone().unwrap();
                    let s = store.lock().unwrap();
                    let app_ev = s.events_for(std::path::Path::new("app.tsx"));
                    assert_eq!(
                        app_ev.len(),
                        1,
                        "a changed file's baseline is recorded from the scan, unopened"
                    );
                    assert_eq!(
                        app_ev[0].kind,
                        kyde_local_history::EventKind::External,
                        "anything the scan catches is an External change, never a plain Change"
                    );
                    assert_eq!(
                        s.events_for(std::path::Path::new("new.txt")).len(),
                        1,
                        "an externally-created (untracked) file records its baseline too"
                    );
                }
                // Now edit app.tsx entirely outside Kyde: straight to disk, no save path,
                // no reopen — then scan again, as a watcher-driven refresh would.
                std::fs::write(dir.join("app.tsx"), "const a = 99;\n").unwrap();
                k.lh_scan_external(cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                let store = k.lh.store.clone().unwrap();
                let s = store.lock().unwrap();
                let ev = s.events_for(std::path::Path::new("app.tsx"));
                assert_eq!(
                    ev.len(),
                    2,
                    "the external edit is captured as a new snapshot"
                );
                assert_eq!(
                    ev[0].kind,
                    kyde_local_history::EventKind::External,
                    "and it's labeled as an external change, not an in-app save"
                );
                assert_eq!(s.content(&ev[0].hash).unwrap(), "const a = 99;\n");
            })
            .unwrap();
    }

    /// Local history revert: selecting a change and undoing it rewrites the file to its
    /// pre-change content, stamps a "Before revert" label (the pre-revert state stays
    /// recoverable), and reloads the timeline. Model B: to get back to `v1` you undo the
    /// change that produced the current `v2` (its row), which reverts to the state before.
    #[gpui::test]
    fn local_history_revert_restores_the_snapshot(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                lh_test_store(k, &dir);
                // Seed an older snapshot, then the current state.
                let store = k.lh.store.clone().unwrap();
                {
                    let mut s = store.lock().unwrap();
                    use kyde_local_history::EventKind;
                    s.record(
                        std::path::Path::new("app.tsx"),
                        "const a = 1;\n",
                        EventKind::Change,
                        None,
                        1_000,
                    )
                    .unwrap();
                    s.record(
                        std::path::Path::new("app.tsx"),
                        "const a = 2;\n",
                        EventKind::Change,
                        None,
                        2_000,
                    )
                    .unwrap();
                }
                k.lh.path = Some(PathBuf::from("app.tsx"));
                k.lh_reload(cx);
                assert_eq!(k.lh.events.len(), 2);
                // Undo the newest change (the one that produced current `v2`, row 0):
                // reverting it restores the state before = `v1`.
                k.lh_select(0, cx);
                k.lh_revert_to_selected(cx);
            })
            .unwrap();
        cx.run_until_parked(); // background "Before revert" record + refresh land
        handle
            .update(cx, |k, _w, _cx| {
                assert_eq!(
                    std::fs::read_to_string(dir.join("app.tsx")).unwrap(),
                    "const a = 1;\n",
                    "undoing the change restores the state before it"
                );
                let store = k.lh.store.clone().unwrap();
                let s = store.lock().unwrap();
                let ev = s.events_for(std::path::Path::new("app.tsx"));
                assert!(
                    ev.iter()
                        .any(|e| e.label.as_deref() == Some("Before revert")),
                    "the pre-revert state is stamped into the timeline"
                );
            })
            .unwrap();
    }

    /// The master switch: with local history disabled nothing is recorded — no store is
    /// opened, and every note/flush call is a no-op.
    #[gpui::test]
    fn local_history_disabled_records_nothing(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.lh.cfg = kyde_config::history::HistoryCfg {
                    enabled: false,
                    retention_days: 7,
                    throttle_secs: 1,
                };
                k.lh_sync_store(cx);
                assert!(k.lh.store.is_none(), "disabled → no store");
                k.open_file(PathBuf::from("app.tsx"), cx);
                k.lh_note_save(std::path::Path::new("app.tsx"), cx);
                assert!(k.lh.pending.is_empty(), "disabled → nothing pending");
                assert!(!k.lh.flush_scheduled);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(k.lh.store.is_none(), "still no store after settling");
            })
            .unwrap();
    }

    /// Virtualization guard for big files — the regression that *did* slip through: a
    /// 37k-line `package-lock.json` scrolled at ~30fps because the editor shaped a line (and
    /// a fold chevron) for **every row in the file** each frame, not just the on-screen band.
    /// Pure `perf_*` tests couldn't catch it (the cost is in the windowed render path), and
    /// the panic-only screen test didn't open a big file. This opens a 15k-line file in the
    /// real Kyde layout (its scroll container clips the editor) and asserts the last frame
    /// shaped only ≈ the visible window, not the whole file. Revert the windowing and
    /// `shaped` jumps to the file's row count → this fails.
    #[gpui::test]
    fn big_file_editor_only_shapes_visible_rows(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        // 15k lines of foldable JSON (objects → a fold start on most lines, the exact shape
        // that made the chevron-shaping cost O(file)).
        let mut big = String::from("{\n");
        for i in 0..15000 {
            big.push_str(&format!("  \"key_{i}\": {{ \"n\": {i} }},\n"));
        }
        big.push_str("  \"end\": true\n}\n");
        std::fs::write(dir.join("big.json"), &big).unwrap();

        handle
            .update(cx, |k, _w, cx| {
                k.mode = Mode::Browse;
                k.open_file(PathBuf::from("big.json"), cx);
            })
            .unwrap();
        // Let async highlight/fold land, then force a painted frame.
        for _ in 0..3 {
            cx.refresh().unwrap();
            cx.run_until_parked();
        }

        handle
            .update(cx, |k, _w, cx| {
                let ed = k.browse.editor.read(cx);
                let (shaped, rows) = (ed.shaped_row_count(), ed.display_row_count());
                assert!(rows > 5000, "expected a big file ({rows} display rows)");
                // Visible band + 12-row overscan each side is well under a few hundred; the
                // whole-file count would be ~15000. A loose ceiling catches the regression
                // without depending on the exact test window height.
                assert!(
                    shaped < 600,
                    "editor shaped {shaped} rows of a {rows}-row file — virtualization broke \
                     (should shape only the on-screen window)"
                );
            })
            .unwrap();
    }

    /// Render every screen — with the FPS monitor ON — and assert none panics. This is the
    /// project's broad runtime guard: it actually drives the render cycle (layout + prepaint
    /// + paint) for each view, the category that pure-function/`perf_*` tests can't reach.
    /// (Headless can't measure real GPU fps — virtual time, no Metal — so per-frame *cost* is
    /// guarded by the deterministic `perf_*` tests instead; this guards correctness/panics.)
    #[gpui::test]
    fn every_screen_renders_without_panic(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let settle = |cx: &mut TestAppContext| {
            cx.refresh().unwrap(); // mark all windows dirty → repaint on park
            cx.run_until_parked();
        };

        // FPS monitor on for the whole sweep (exercises the request_animation_frame +
        // render-timing path on every screen too).
        handle.update(cx, |k, _w, _cx| k.fps.show = true).unwrap();
        settle(cx);

        // Browse with a file open in the editor.
        handle
            .update(cx, |k, _w, cx| {
                k.open_file(std::path::PathBuf::from("app.tsx"), cx);
            })
            .unwrap();
        settle(cx);

        // Find bar (cmd-F) over the open file.
        handle
            .update(cx, |k, w, cx| k.open_find(FindHost::Main, false, w, cx))
            .unwrap();
        settle(cx);

        // Go-to-File finder overlay.
        handle
            .update(cx, |k, w, cx| k.act_go_to_file(&GoToFile, w, cx))
            .unwrap();
        settle(cx);
        handle
            .update(cx, |k, _w, _cx| k.finder.open = false)
            .unwrap();

        // Commit view with a changed file selected → the side-by-side diff renders.
        handle
            .update(cx, |k, _w, cx| {
                k.enter_commit(cx);
                k.select_with(0, Some(cx));
            })
            .unwrap();
        settle(cx);

        // Full-screen Show-Diff view (Rollback → View Diff), then back out of it.
        handle
            .update(cx, |k, _w, cx| k.menu_show_diff(0, cx))
            .unwrap();
        settle(cx);
        handle
            .update(cx, |k, _w, cx| k.close_diff_view(cx))
            .unwrap();
        settle(cx);

        // History view: the commit log with its graph column + the selected commit's diff.
        handle.update(cx, |k, _w, cx| k.enter_history(cx)).unwrap();
        settle(cx);

        // Branch popup.
        handle.update(cx, super::Kyde::toggle_branch_popup).unwrap();
        settle(cx);
        handle
            .update(cx, |k, _w, _cx| k.branch.popup_open = false)
            .unwrap();

        // Worktree popup (seed a fake linked worktree so the rows render; the badge
        // gather runs its background statuses harmlessly against these paths).
        handle
            .update(cx, |k, w, cx| {
                k.worktree.list = vec![
                    git::Worktree {
                        path: dir.clone(),
                        branch: Some("main".into()),
                        head: "0000000000000000000000000000000000000000".into(),
                        is_main: true,
                    },
                    git::Worktree {
                        path: dir.join("linked-wt"),
                        branch: Some("agent/task".into()),
                        head: "1111111111111111111111111111111111111111".into(),
                        is_main: false,
                    },
                ];
                k.toggle_worktree_popup(w, cx);
            })
            .unwrap();
        settle(cx);
        handle
            .update(cx, |k, _w, _cx| k.worktree.popup_open = false)
            .unwrap();

        // Delete-confirmation modal.
        handle
            .update(cx, |k, _w, cx| k.open_delete(dir.join("new.txt"), cx))
            .unwrap();
        settle(cx);
        handle
            .update(cx, |k, _w, _cx| k.delete_target = None)
            .unwrap();

        // Onboarding / keymap picker overlay.
        handle
            .update(cx, |k, _w, _cx| k.onboarding.open = true)
            .unwrap();
        settle(cx);
        handle
            .update(cx, |k, _w, _cx| k.onboarding.open = false)
            .unwrap();

        // Plugin manager (native modal window).
        handle
            .update(cx, |k, w, cx| k.act_open_plugins(&OpenPlugins, w, cx))
            .unwrap();
        settle(cx);
        handle
            .update(cx, |k, _w, cx| k.close_modal_window(ModalKind::Plugins, cx))
            .unwrap();
        settle(cx);

        // Font preview (native modal window).
        handle
            .update(cx, |k, w, cx| k.run_palette(PaletteAction::Fonts, w, cx))
            .unwrap();
        settle(cx);
        handle
            .update(cx, |k, _w, cx| k.close_modal_window(ModalKind::Fonts, cx))
            .unwrap();
        settle(cx);

        // Clear-data confirmation (native modal window; render only — never click confirm).
        handle
            .update(cx, |k, w, cx| k.act_clear_data(&ClearData, w, cx))
            .unwrap();
        settle(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.close_modal_window(ModalKind::ClearData, cx);
            })
            .unwrap();
        settle(cx);

        // Rollback native window.
        handle
            .update(cx, |k, _w, cx| k.open_rollback_path(PathBuf::new(), cx))
            .unwrap();
        settle(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.close_modal_window(ModalKind::Rollback, cx);
            })
            .unwrap();
        settle(cx);

        // Push confirmation native window.
        handle
            .update(cx, |k, _w, cx| k.open_push_modal(cx))
            .unwrap();
        settle(cx);
        handle
            .update(cx, |k, _w, cx| k.close_modal_window(ModalKind::Push, cx))
            .unwrap();
        settle(cx);

        // Projects landing view (no repo open).
        handle.update(cx, |k, _w, _cx| k.repo_root = None).unwrap();
        settle(cx);

        // No panic across any screen = pass.
    }

    /// Shortcut labels: the macOS glyphs there ("⌘⇧O"); off macOS words joined with "+"
    /// ("Ctrl+Shift+O"), `cmd` shown as the Ctrl it binds.
    #[test]
    fn shortcut_labels_follow_the_platform() {
        assert_eq!(key_glyphs("cmd-shift-o"), ["⌘", "⇧", "O"]);
        assert_eq!(key_glyphs("cmd-alt-left").concat(), "⌘⌥←");
        assert_eq!(key_glyphs("ctrl-`").concat(), "⌃`");
        for (key, words) in [
            ("cmd-shift-o", "Ctrl+Shift+O"),
            ("cmd-alt-left", "Ctrl+Alt+←"),
            ("ctrl-`", "Ctrl+`"),
            ("cmd-,", "Ctrl+,"),
            ("cmd--", "Ctrl+-"),
            ("cmd-enter", "Ctrl+Enter"),
            ("cmd-shift-]", "Ctrl+Shift+]"),
            ("cmd-ctrl-x", "Ctrl+X"),
            ("shift-f3", "Shift+F3"),
            ("f2", "F2"),
        ] {
            assert_eq!(key_words(key).join("+"), words, "{key}");
        }
        let save = if cfg!(target_os = "macos") {
            "⌘S"
        } else {
            "Ctrl+S"
        };
        assert_eq!(pretty_key("cmd-s"), save);
    }

    #[test]
    fn url_encodes_query() {
        assert_eq!(url_encode("a b/c?d"), "a%20b%2Fc%3Fd");
        assert_eq!(url_encode("safe-_.~"), "safe-_.~");
    }

    #[test]
    fn issue_url_targets_repo_and_has_title_body() {
        let url = crash_issue_url("=== panic at src/x.rs:1 ===\nboom\nbacktrace…");
        assert!(url.starts_with("https://github.com/kyle-ssg/Kyde/issues/new?title="));
        assert!(url.contains("&body="));
        assert!(url.contains("boom") || url.contains("Crash"));
    }

    /// ⌃` opens the panel + spawns the first tab, and ⌘W (``act_close_terminal_tab``) closes the
    /// active tab — the last one hides the panel. Exercises the real gpui wiring (window +
    /// PTY-backed ``TerminalView``s + the ``TermPanel`` state), not just the pure state machine.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn terminal_toggle_opens_and_cmd_w_closes(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, window, cx| {
                k.act_toggle_terminal(&ToggleTerminal, window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(k.term.panel.open, "⌃` opens the panel");
                assert_eq!(k.term.tabs.len(), 1, "first tab spawned on open");
            })
            .unwrap();
        // A second tab, then ⌘W closes the active one → one remains, panel stays open.
        handle
            .update(cx, |k, _w, cx| k.new_terminal_tab(cx))
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, window, cx| {
                assert_eq!(k.term.tabs.len(), 2);
                k.act_close_terminal_tab(&CloseTerminalTab, window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert_eq!(k.term.tabs.len(), 1, "⌘W closes the active tab");
                assert!(k.term.panel.open, "panel stays open while a tab remains");
            })
            .unwrap();
        // ⌘W the last tab → the panel hides.
        handle
            .update(cx, |k, window, cx| {
                k.act_close_terminal_tab(&CloseTerminalTab, window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(k.term.tabs.is_empty());
                assert!(!k.term.panel.open, "closing the last tab hides the panel");
            })
            .unwrap();
    }

    /// Entering the Agents view fills every space's branch + git badges off the UI thread.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_refresh_fills_branch_and_git(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.spaces = vec![kyde_config::agents::Space {
                    path: dir.clone(),
                    ..Default::default()
                }];
                k.switch_mode(Mode::Agents, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(
                    k.agents.branches.contains_key(&dir),
                    "branch: {:?}",
                    k.agents.branches
                );
                assert!(k.agents.git_spaces.contains(&dir));
                assert_eq!(k.agents.git.get(&dir).map(|g| g.changed), Some(2));
            })
            .unwrap();
    }

    /// Entering the Agents view loads every GitHub tab's lists, not only the one on show, so
    /// each tab's count is there before it's clicked. (A test run asks `gh` for none of them:
    /// it checks each tab was loaded.)
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_view_loads_every_tabs_counts(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.switch_mode(Mode::Agents, cx);
                assert!(k.agents.side_tab == SideTab::Code);
                for (tab, name) in [
                    (SideTab::Issues, "issues"),
                    (SideTab::Prs, "pull requests"),
                    (SideTab::Ci, "CI"),
                ] {
                    assert!(k.agents.gh_fetched.contains_key(&tab), "{name}");
                }
            })
            .unwrap();
    }

    /// A rename field opens focused with its name selected, so the first key typed replaces
    /// it (#229) — here New Group, picked from the ⊕ menu with real clicks.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_new_group_types_over_its_name(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
            })
            .unwrap();
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();
        let none = gpui::Modifiers::none();
        let add = vcx.debug_bounds("agents-add").expect("the ⊕ button");
        vcx.simulate_click(add.center(), none);
        vcx.run_until_parked();
        let row = vcx.debug_bounds("menu-row-1").expect("its New Group row");
        vcx.simulate_click(row.center(), none);
        vcx.run_until_parked();
        vcx.simulate_input("Work");
        handle
            .update(&mut vcx, |k, _w, cx| {
                assert!(matches!(k.agents.renaming, Some(RenameTarget::Group(_))));
                assert_eq!(k.agents.rename_input.read(cx).text(), "Work");
            })
            .unwrap();
    }

    /// An agent tab's model, in its pane's corner — through the real hook files and poll: a
    /// fresh session shows the model it started on before any reply, a `/model` switch its
    /// session file records replaces it, and its menu won't type a switch where Claude's input
    /// box isn't (here a plain shell — as for a dialog).
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_tab_shows_and_switches_its_model(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let id = handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
                k.agents_new_tab(dir.clone(), true, None, cx);
                k.agents.tabs[&dir].tabs.last().unwrap().id.clone()
            })
            .unwrap();
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();
        let transcript = dir.join("s1.jsonl");
        let report = |vcx: &mut gpui::VisualTestContext, event: serde_json::Value| {
            std::thread::sleep(std::time::Duration::from_millis(20)); // a new mtime
            let mut event = event;
            event["session_id"] = "s1".into();
            event["transcript_path"] = transcript.to_string_lossy().into_owned().into();
            std::fs::write(agents::state_path(&id), event.to_string()).unwrap();
            handle
                .update(vcx, |k, _w, cx| k.agents_poll_hooks(cx))
                .unwrap();
            vcx.run_until_parked();
            handle
                .update(vcx, |k, _w, _cx| k.agents.tabs[&dir].tabs[0].model.clone())
                .unwrap()
        };
        let start = serde_json::json!({
            "hook_event_name": "SessionStart",
            "source": "startup",
            "model": "claude-opus-5-5",
        });
        assert_eq!(report(&mut vcx, start).as_deref(), Some("Opus 5.5"));
        let corner = vcx
            .debug_bounds("agents-model")
            .expect("the model, in the corner");
        let switched = serde_json::json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": "<local-command-stdout>Set model to Fable 5.2 and saved as your \
                            default for new sessions</local-command-stdout>",
            },
        });
        std::fs::write(&transcript, format!("{switched}\n")).unwrap();
        let stop = serde_json::json!({ "hook_event_name": "Stop" });
        assert_eq!(report(&mut vcx, stop).as_deref(), Some("Fable 5.2"));
        vcx.simulate_click(corner.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        handle
            .update(&mut vcx, |k, _w, _cx| {
                let menu = k.context_menu.as_ref().expect("its menu");
                assert!(
                    matches!(menu.entries.as_slice(), [views::MenuEntry::Note(_)]),
                    "no models to pick — a `/model` would land in the shell"
                );
            })
            .unwrap();
    }

    /// The project's own checkout is shared, so its row is always its branch: not its agent's
    /// AI title, not the project's name, and a double-click doesn't rename it.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_checkout_row_is_always_its_branch(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.command = "true".into();
                k.agents.cfg.spaces = vec![kyde_config::agents::Space {
                    path: dir.clone(),
                    ..Default::default()
                }];
                k.switch_mode(Mode::Agents, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.row.ai_title = true;
                k.agents.cfg.names.insert(dir.clone(), "My project".into());
                k.agents.contexts.insert(
                    dir.clone(),
                    agents::AgentContext {
                        title: Some("Reframe the README".into()),
                        ..Default::default()
                    },
                );
                let branch = k.agents.branches.get(&dir).cloned().expect("branch read");
                assert_eq!(k.agents_wt_title(&dir, &dir), branch);
                cx.notify();
            })
            .unwrap();
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();
        let leaf = dir.file_name().unwrap().to_string_lossy().into_owned();
        let sel: &'static str = Box::leak(format!("agents-wt-{leaf}").into_boxed_str());
        let at = vcx.debug_bounds(sel).expect("the checkout's row").center();
        for click_count in 1..=2 {
            vcx.simulate_event(gpui::MouseDownEvent {
                position: at,
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::none(),
                click_count,
                first_mouse: false,
            });
            vcx.simulate_event(gpui::MouseUpEvent {
                position: at,
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::none(),
                click_count,
            });
        }
        handle
            .update(&mut vcx, |k, _w, _cx| assert_eq!(k.agents.renaming, None))
            .unwrap();
    }

    /// A project's checkout with no session in it is only a place to start one: its row drops
    /// the CI icon and git badges that a linked worktree's row still shows.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_checkout_row_without_a_session_is_empty(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let wt = PathBuf::from(format!("{}-wt", dir.display()));
        let _ = std::fs::remove_dir_all(&wt);
        git(
            &dir,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "wt-branch",
                wt.to_str().unwrap(),
            ],
        );
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.command = "true".into();
                k.agents.cfg.spaces = vec![kyde_config::agents::Space {
                    path: dir.clone(),
                    worktrees: vec![wt.clone()],
                    ..Default::default()
                }];
                k.switch_mode(Mode::Agents, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                let branch = k.agents.branches.get(&dir).cloned().expect("branch read");
                let run = |id: u64, branch: &str| {
                    format!(
                        r#"{{"databaseId":{id},"number":{id},"workflowName":"ci",
                            "headBranch":"{branch}","status":"completed",
                            "conclusion":"failure"}}"#
                    )
                };
                let json = format!("[{},{}]", run(1, &branch), run(2, "wt-branch"));
                let runs = kyde_git::github::parse_runs(&json).unwrap();
                // Seeded, so nothing asks GitHub.
                k.agents
                    .gh_fetched
                    .insert(SideTab::Ci, std::time::Instant::now());
                k.agents.ci.runs.insert(dir.clone(), GhList::Ready(runs));
                for p in [&dir, &wt] {
                    k.agents.git.insert(p.clone(), agents::WtGit::default());
                }
                cx.notify();
            })
            .unwrap();
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();
        let mut shown = |what: &str, p: &std::path::Path| {
            let leaf = p.file_name().unwrap().to_string_lossy();
            let sel: &'static str = Box::leak(format!("agents-wt-git-{what}{leaf}").into());
            vcx.debug_bounds(sel).is_some()
        };
        assert!(shown("ci-", &wt), "the worktree's CI icon");
        assert!(shown("", &wt), "the worktree's git badges");
        assert!(!shown("ci-", &dir), "no CI icon on the empty checkout");
        assert!(!shown("", &dir), "no git badges on the empty checkout");
        let _ = std::fs::remove_dir_all(&wt);
    }

    /// The CI tab: a failed run that a newer run of its workflow + branch superseded offers
    /// no retry — only the way to the latest (an old deploy must not be re-run over a new one).
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_ci_superseded_run_points_at_the_latest(cx: &mut TestAppContext) {
        use kyde_git::github::{Job, LogLevel, LogRow, RunDetail};
        let (handle, dir) = boot(cx);
        let runs = kyde_git::github::parse_runs(
            r#"[{"databaseId":2,"number":8,"workflowName":"deploy","headBranch":"main",
                 "status":"completed","conclusion":"failure"},
                {"databaseId":1,"number":7,"workflowName":"deploy","headBranch":"main",
                 "status":"completed","conclusion":"failure"}]"#,
        )
        .unwrap();
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.spaces = vec![kyde_config::agents::Space {
                    path: dir.clone(),
                    ..Default::default()
                }];
                k.switch_mode(Mode::Agents, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                // Seeded, so nothing asks GitHub.
                k.agents
                    .gh_fetched
                    .insert(SideTab::Ci, std::time::Instant::now());
                k.agents
                    .ci
                    .runs
                    .insert(dir.clone(), GhList::Ready(runs.clone()));
                k.agents_show_tab(SideTab::Ci, cx);
                k.agents.gh_selected = Some((dir.clone(), SideTab::Ci, 1));
                k.agents.ci.detail = Some(Ok(RunDetail {
                    run: runs[1].clone(),
                    jobs: vec![Job {
                        id: 9,
                        name: "deploy".into(),
                        status: "completed".into(),
                        conclusion: "failure".into(),
                        started_at: String::new(),
                        completed_at: String::new(),
                        url: String::new(),
                        steps: Vec::new(),
                        errors: Vec::new(),
                    }],
                }));
                k.agents.ci.log = Some(Ok(std::sync::Arc::new(vec![LogRow::Line {
                    text: "boom".into(),
                    level: LogLevel::Failure,
                }])));
                cx.notify();
            })
            .unwrap();
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("agents-ci-retry").is_none());
        let latest = vcx
            .debug_bounds("agents-ci-latest")
            .expect("the way to the latest run");
        vcx.simulate_click(latest.center(), gpui::Modifiers::none());
        handle
            .update(&mut vcx, |k, _w, _cx| {
                assert!(k.agents.gh_selected == Some((dir.clone(), SideTab::Ci, 2)));
            })
            .unwrap();
    }

    /// The Agents header's bulk PR button (on every tab) offers only what's new for an agent:
    /// PRs you're asked to review at a head commit no agent has reviewed, and your own with
    /// review comments newer than the ones last actioned. One window lists them all ticked,
    /// by project, each with a select-all; handing one over takes it off the list until
    /// there's more.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_prs_bulk_offers_only_whats_new(cx: &mut TestAppContext) {
        use kyde_git::github::{PrActivity, PullRequest};
        let (handle, dir) = boot(cx);
        let pr = |number: u64, mine, asked, oid: &str, unresolved, at: &str| PrActivity {
            pr: PullRequest {
                number,
                title: "t".into(),
                url: String::new(),
                author: "a".into(),
                head: format!("h{number}"),
                draft: false,
            },
            mine,
            asked,
            head_oid: oid.into(),
            unresolved,
            feedback_at: at.into(),
        };
        let acted = |head: &str, at: &str| kyde_config::agents::PrActed {
            reviewed_head: head.into(),
            comments_at: at.into(),
            follow: false,
        };
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.spaces = vec![kyde_config::agents::Space {
                    path: dir.clone(),
                    ..Default::default()
                }];
                k.switch_mode(Mode::Agents, cx);
            })
            .unwrap();
        cx.run_until_parked();
        let (day1, day2) = ("2026-12-01T10:00:00Z", "2026-12-02T10:00:00Z");
        handle
            .update(cx, |k, _w, cx| {
                // Seeded, so nothing asks GitHub.
                k.agents
                    .gh_fetched
                    .insert(SideTab::Prs, std::time::Instant::now());
                let key = |n| kyde_config::agents::pr_key(&dir, n);
                k.agents.cfg.pr_acted.insert(key(3), acted("o3", ""));
                k.agents.cfg.pr_acted.insert(key(4), acted("o4-old", ""));
                k.agents.cfg.pr_acted.insert(key(6), acted("", day1));
                k.agents.pr_activity.insert(
                    dir.clone(),
                    vec![
                        // Other people's: only where you're asked, only new code.
                        pr(1, false, true, "o1", 0, ""),
                        pr(2, false, false, "o2", 0, ""),
                        pr(3, false, true, "o3", 0, ""),
                        pr(4, false, true, "o4-new", 0, ""),
                        // Yours: only comments newer than the ones last actioned.
                        pr(5, true, false, "o5", 2, day2),
                        pr(6, true, false, "o6", 1, day1),
                        pr(7, true, false, "o7", 0, ""),
                    ],
                );
                // Outside the tabs: it's there on Code, not only on Pull Requests.
                k.agents.side_tab = SideTab::Code;
                cx.notify();
            })
            .unwrap();
        let numbers = |v: &[PrJob]| -> Vec<u64> { v.iter().map(|(_, a)| a.pr.number).collect() };
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();
        handle
            .update(&mut vcx, |k, _w, _cx| {
                let b = k.agents_bulk_targets();
                assert_eq!(
                    (numbers(&b.review), numbers(&b.comments)),
                    (vec![1, 4], vec![5])
                );
                assert_eq!(k.agents_bulk_count(), 3, "the header's count agrees");
            })
            .unwrap();
        let bulk = vcx
            .debug_bounds("agents-bulk")
            .expect("the bulk PR button, on every tab");
        vcx.simulate_click(bulk.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        handle
            .update(&mut vcx, |k, _w, cx| {
                assert!(k.agents.prs_screen, "it opens the Pull Requests screen");
                let (review, comments) = k.agents_bulk_ticked();
                assert_eq!((review.len(), comments.len()), (2, 1), "all ticked");
                // A project's checkbox: some unticked → tick them all; all ticked → untick
                // them all — only that project's.
                let other = dir.with_extension("other");
                k.agents
                    .bulk
                    .review
                    .push((other, pr(8, false, true, "o8", 0, "")));
                k.agents.bulk_skip.insert((false, dir.clone(), 1));
                k.agents_bulk_tick_project(&dir, cx);
                assert_eq!(
                    k.agents_bulk_ticked().0.len(),
                    3,
                    "the project's ticked again"
                );
                k.agents_bulk_tick_project(&dir, cx);
                let (review, comments) = k.agents_bulk_ticked();
                assert_eq!((numbers(&review), comments.len()), (vec![8], 0));
                k.agents.bulk.review.pop();
                // Left unticked, the project starts so the next time the screen opens…
                k.agents_prs_close(cx);
                k.agents_bulk_open(cx);
                let (review, comments) = k.agents_bulk_ticked();
                assert_eq!((review.len(), comments.len()), (0, 0), "kept unticked");
                // …until it's ticked again.
                k.agents_bulk_tick_project(&dir, cx);
                k.agents_prs_close(cx);
                k.agents_bulk_open(cx);
                assert_eq!(k.agents_bulk_ticked().0.len(), 2, "ticked: forgotten");
                // Untick #1's review: the run leaves it out.
                k.agents.bulk_skip.insert((false, dir.clone(), 1));
                let (review, _) = k.agents_bulk_ticked();
                assert_eq!(numbers(&review), vec![4]);
                // Handed over: gone until there's more.
                k.agents_mark_acted(&dir, 4, false, cx);
                k.agents_mark_acted(&dir, 5, true, cx);
                let b = k.agents_bulk_targets();
                assert_eq!(
                    (numbers(&b.review), numbers(&b.comments)),
                    (vec![1], vec![])
                );
                // A new comment on #5 and a new commit on #4: back they come.
                if let Some(list) = k.agents.pr_activity.get_mut(&dir) {
                    list[3].head_oid = "o4-newer".into();
                    list[4].feedback_at = "2026-12-03T10:00:00Z".into();
                }
                let b = k.agents_bulk_targets();
                assert_eq!(
                    (numbers(&b.review), numbers(&b.comments)),
                    (vec![1, 4], vec![5])
                );
                // The click asked GitHub again: the open window takes what comes back,
                // #1 still unticked.
                assert!(k.agents.bulk_checking.contains(&dir), "the click re-reads");
                let mut list = k.agents.pr_activity[&dir].clone();
                list.push(pr(9, false, true, "o9", 0, ""));
                k.agents_set_pr_activity(dir.clone(), list, cx);
                assert!(k.agents.bulk_checking.is_empty());
                let (review, comments) = k.agents_bulk_ticked();
                assert_eq!(
                    (numbers(&review), numbers(&comments)),
                    (vec![4, 9], vec![5])
                );
            })
            .unwrap();
        // Escape goes back.
        handle
            .update(&mut vcx, |k, w, cx| {
                k.act_escape(&EscapeKey, w, cx);
                assert!(!k.agents.prs_screen, "Escape leaves the screen");
            })
            .unwrap();
    }

    /// A titled tooltip whose text runs to a second line is as tall as what it holds (a
    /// tooltip is laid out with no width to fill, so the text has to be measured wrapped).
    /// In a window of its own: the hover delay moves the clock, which a `Kyde` window's
    /// pending saves would ride into the config the other tests share.
    #[gpui::test]
    fn titled_tip_is_as_tall_as_its_wrapped_text(cx: &mut TestAppContext) {
        struct Host;
        impl Render for Host {
            fn render(&mut self, _w: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
                div()
                    .id("host")
                    .debug_selector(|| "host".into())
                    .size(px(40.0))
                    .tooltip(ui::tip_titled("Title", "several words of text ".repeat(8)))
            }
        }
        let (_host, vcx) = cx.add_window_view(|_w, _cx| Host);
        let host = vcx.debug_bounds("host").expect("the hovered element");
        vcx.simulate_mouse_move(host.center(), None, gpui::Modifiers::none());
        vcx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        vcx.run_until_parked();
        let line = vcx.debug_bounds("tip-title").expect("the tooltip").size;
        let text = vcx.debug_bounds("tip-text").expect("its text").size;
        assert!(
            text.height >= line.height * 2.0,
            "wrapped text in a box one line tall: {text:?} against a line of {line:?}"
        );
    }

    /// Watching: what's new on a PR handed over from the window with "keep watching" ticked
    /// (while it still is), or on any PR of a watched project, is followed up by itself — new
    /// commits on another's, new comments on yours (in a thread, or in its conversation since
    /// your last word) — and never waits in the bulk window. A
    /// watched PR stays followed off the list (your review no longer asked for) until it's
    /// merged or closed, which takes its record, watch and all, with it.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_prs_follow_up_only_watched_ones(cx: &mut TestAppContext) {
        use kyde_git::github::{PrActivity, PullRequest};
        let (handle, dir) = boot(cx);
        let pr = |number: u64, mine, oid: &str, unresolved, at: &str| PrActivity {
            pr: PullRequest {
                number,
                title: "t".into(),
                url: String::new(),
                author: "a".into(),
                head: format!("h{number}"),
                draft: false,
            },
            mine,
            asked: !mine,
            head_oid: oid.into(),
            unresolved,
            feedback_at: at.into(),
        };
        let acted = |head: &str, at: &str, follow| kyde_config::agents::PrActed {
            reviewed_head: head.into(),
            comments_at: at.into(),
            follow,
        };
        let (day1, day2) = ("2026-12-01T10:00:00Z", "2026-12-02T10:00:00Z");
        let numbers = |v: &[PrJob]| -> Vec<u64> { v.iter().map(|(_, a)| a.pr.number).collect() };
        handle
            .update(cx, |k, _w, _cx| {
                k.agents.cfg.spaces = vec![kyde_config::agents::Space {
                    path: dir.clone(),
                    ..Default::default()
                }];
                k.agents.git_spaces.insert(dir.clone());
                let key = |n| kyde_config::agents::pr_key(&dir, n);
                k.agents.cfg.pr_acted.insert(key(1), acted("o1", "", true));
                k.agents.cfg.pr_acted.insert(key(2), acted("o2", "", false));
                k.agents.cfg.pr_acted.insert(key(3), acted("", day1, true));
                k.agents.cfg.pr_acted.insert(key(4), acted("o4", "", true));
                k.agents.pr_activity.insert(
                    dir.clone(),
                    vec![
                        // New commits: watched, and not.
                        pr(1, false, "o1-new", 0, ""),
                        pr(2, false, "o2-new", 0, ""),
                        // New comments on yours, watched.
                        pr(3, true, "o3", 1, day2),
                        // Watched, but nothing new.
                        pr(4, false, "o4", 0, ""),
                        // Yours, no threads, but someone said something to you since your
                        // last word: not watched.
                        pr(5, true, "o5", 0, day2),
                    ],
                );
                assert!(k.agents.cfg.pr_follow, "on unless you turn it off");
                let (review, comments) = k.agents_follow_up_targets(&dir);
                assert_eq!((numbers(&review), numbers(&comments)), (vec![1], vec![3]));
                let b = k.agents_bulk_targets();
                assert_eq!(
                    (numbers(&b.review), numbers(&b.comments)),
                    (vec![2], vec![5])
                );
                // Watching off: they all wait in the window.
                k.agents.cfg.pr_follow = false;
                let (review, comments) = k.agents_follow_up_targets(&dir);
                assert!(review.is_empty() && comments.is_empty());
                let b = k.agents_bulk_targets();
                assert_eq!(
                    (numbers(&b.review), numbers(&b.comments)),
                    (vec![1, 2], vec![3, 5])
                );
                // The whole project watched: all of it is picked up, none of it waits.
                k.agents.cfg.spaces[0].watch_prs = true;
                let (review, comments) = k.agents_follow_up_targets(&dir);
                assert_eq!(
                    (numbers(&review), numbers(&comments)),
                    (vec![1, 2], vec![3, 5])
                );
                assert_eq!(k.agents_bulk_count(), 0);
                k.agents.cfg.spaces[0].watch_prs = false;
            })
            .unwrap();
        handle
            .update(cx, |k, _w, cx| {
                // Off the list (reviewed, so no longer asked): an unwatched one is forgotten,
                // a watched one is still followed — by number…
                let list: Vec<PrActivity> = k.agents.pr_activity[&dir][2..].to_vec();
                k.agents_set_pr_activity(dir.clone(), list, cx);
                let key = |n| kyde_config::agents::pr_key(&dir, n);
                assert!(!k.agents.cfg.pr_acted.contains_key(&key(2)));
                assert!(k.agents.cfg.pr_acted[&key(1)].follow);
                assert_eq!(k.agents_watched_prs(&dir), vec![1, 3, 4]);
                // …until GitHub says it's merged: then nothing of it is kept.
                k.agents_drop_prs(&dir, &[1], cx);
                assert!(!k.agents.cfg.pr_acted.contains_key(&key(1)));
                assert_eq!(k.agents_watched_prs(&dir), vec![3, 4]);
            })
            .unwrap();
    }

    /// New commits on a watched PR wait while its review's agent is on it — working, just
    /// started on its task, or being talked to — and are re-reviewed by themselves once it's
    /// done, even with its tab still open; the re-review takes over from the finished tabs
    /// no one talked to.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_watched_pr_rereviewed_once_its_review_tab_is_done(cx: &mut TestAppContext) {
        use kyde_config::agents::HandoverKind;
        use kyde_git::github::{PrActivity, PullRequest};
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                k.agents_new_tab(dir.clone(), true, Some("Review #1".into()), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                let pr = PrActivity {
                    pr: PullRequest {
                        number: 1,
                        title: "t".into(),
                        url: String::new(),
                        author: "a".into(),
                        head: "h1".into(),
                        draft: false,
                    },
                    mine: false,
                    asked: false,
                    head_oid: "o1-new".into(),
                    unresolved: 0,
                    feedback_at: String::new(),
                };
                // The checkout is #1's review, reviewed at an older head, and watched.
                k.agents.git_spaces.insert(dir.clone());
                k.agents.branches.insert(dir.clone(), "h1".into());
                k.agents.cfg.pr_acted.insert(
                    kyde_config::agents::pr_key(&dir, 1),
                    kyde_config::agents::PrActed {
                        reviewed_head: "o1".into(),
                        comments_at: String::new(),
                        follow: true,
                    },
                );
                // Off screen, so the re-review may close any of them.
                k.agents.selected = None;
                let now = std::time::Instant::now();
                let set = |k: &mut Kyde,
                           shown,
                           hook: Option<agents::Hook>,
                           talked: Option<std::time::Instant>| {
                    for t in &mut k.agents.tabs.get_mut(&dir).unwrap().tabs {
                        t.shown = shown;
                        t.hook = hook.clone().map(|h| (h, now));
                        t.talked = talked;
                        t.last_active = now;
                    }
                };
                let mut held = |k: &mut Kyde, why: &str| {
                    k.agents_set_pr_activity(dir.clone(), vec![pr.clone()], cx);
                    assert!(k.agents.cfg.handovers.is_empty(), "held: {why}");
                };
                set(
                    k,
                    agents::AgentState::Working,
                    Some(agents::Hook::Working),
                    None,
                );
                held(k, "it's working");
                set(k, agents::AgentState::Idle, None, None);
                held(k, "it's just started on its task");
                set(
                    k,
                    agents::AgentState::Idle,
                    Some(agents::Hook::Done),
                    Some(now),
                );
                held(k, "you're talking to it");
                assert!(
                    k.agents_superseded_reviews(&dir).is_empty(),
                    "yours to close"
                );
                set(k, agents::AgentState::Idle, Some(agents::Hook::Done), None);
                k.agents_set_pr_activity(dir.clone(), vec![pr.clone()], cx);
                let h = &k.agents.cfg.handovers;
                assert_eq!(
                    h.iter().map(|h| (h.number, h.what)).collect::<Vec<_>>(),
                    vec![(1, HandoverKind::Rereview)],
                    "its tab is still open, its agent done"
                );
                let review = k.agents.tabs[&dir]
                    .tabs
                    .iter()
                    .find(|t| t.prompted)
                    .map(|t| t.id.clone());
                assert!(
                    review.is_some_and(|id| k.agents_superseded_reviews(&dir).contains(&id)),
                    "the re-review takes over from the finished review's tab"
                );
            })
            .unwrap();
    }

    /// A watched project shows its work on the Something new screen: when GitHub was last
    /// checked and what it found (or why it couldn't be), and what was handed to agents by
    /// itself.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_watched_project_shows_its_work(cx: &mut TestAppContext) {
        use kyde_config::agents::HandoverKind;
        use kyde_git::github::{PrActivity, PullRequest};
        let (handle, dir) = boot(cx);
        let pr = |number: u64, mine, asked| PrActivity {
            pr: PullRequest {
                number,
                title: format!("t{number}"),
                url: String::new(),
                author: "a".into(),
                head: format!("h{number}"),
                draft: false,
            },
            mine,
            asked,
            head_oid: "o".into(),
            unresolved: 0,
            feedback_at: String::new(),
        };
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.spaces = vec![kyde_config::agents::Space {
                    path: dir.clone(),
                    watch_prs: true,
                    ..Default::default()
                }];
                k.switch_mode(Mode::Agents, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                k.agents.git_spaces.insert(dir.clone());
                assert_eq!(k.agents_watch_status(&dir).0, "Not checked yet");
                // A read lands: the review asked of you is handed over by itself, and kept.
                k.agents
                    .pr_read
                    .insert(dir.clone(), (std::time::Instant::now(), None));
                k.agents_set_pr_activity(
                    dir.clone(),
                    vec![pr(1, true, false), pr(2, false, true)],
                    cx,
                );
                assert_eq!(
                    k.agents_watch_status(&dir),
                    (
                        "Checked GitHub just now — 1 of yours open, 1 with your review asked for"
                            .to_string(),
                        false
                    )
                );
                let h = &k.agents.cfg.handovers;
                assert_eq!(
                    (h.len(), h[0].number, h[0].what),
                    (1, 2, HandoverKind::Review)
                );
                k.agents_bulk_open(cx);
            })
            .unwrap();
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();
        assert!(
            vcx.debug_bounds("watch-status").is_some(),
            "the project says how it stands"
        );
        assert!(
            vcx.debug_bounds("watch-handover").is_some(),
            "and lists what it handed over"
        );
        // A read that fails says so, instead of nothing.
        handle
            .update(&mut vcx, |k, _w, _cx| {
                let why = Some("no git remotes found".to_string());
                k.agents
                    .pr_read
                    .insert(dir.clone(), (std::time::Instant::now(), why));
                assert_eq!(
                    k.agents_watch_status(&dir),
                    (
                        "Couldn't check GitHub just now: no git remotes found".to_string(),
                        true
                    )
                );
            })
            .unwrap();
    }

    /// Reviews handed over before Kyde kept a record aren't offered again: a PR whose review
    /// worktree already holds its head commit counts as reviewed at it. One with commits its
    /// worktree lacks, no worktree at all, or one whose setup never finished (no origin: Kyde
    /// quit before its agent started) is still offered.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_prs_bulk_recovers_reviews_from_before_the_record(cx: &mut TestAppContext) {
        use kyde_git::github::{PrActivity, PullRequest};
        let (handle, dir) = boot(cx);
        let wts = dir.with_extension("wts");
        let _ = std::fs::remove_dir_all(&wts);
        let (pr7, pr9, pr10) = (wts.join("pr-7"), wts.join("pr-9"), wts.join("pr-10"));
        for wt in [&pr7, &pr9, &pr10] {
            git(
                &dir,
                &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()],
            );
        }
        let out = std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&pr7)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap();
        let head = String::from_utf8(out.stdout).unwrap().trim().to_string();
        assert_eq!(head.len(), 40, "the worktree has a commit");
        let pr = |number: u64, oid: &str| PrActivity {
            pr: PullRequest {
                number,
                title: "t".into(),
                url: String::new(),
                author: "a".into(),
                head: format!("h{number}"),
                draft: false,
            },
            mine: false,
            asked: true,
            head_oid: oid.into(),
            unresolved: 0,
            feedback_at: String::new(),
        };
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.spaces = vec![kyde_config::agents::Space {
                    path: dir.clone(),
                    worktrees: vec![pr7.clone(), pr9.clone(), pr10.clone()],
                    ..Default::default()
                }];
                k.switch_mode(Mode::Agents, cx);
            })
            .unwrap();
        cx.run_until_parked();
        let newer = "89abcdef89abcdef89abcdef89abcdef89abcdef";
        handle
            .update(cx, |k, _w, cx| {
                // pr-7's and pr-9's agents started (by the paths git lists them at); pr-10's
                // setup never finished.
                let started: Vec<PathBuf> = k.agents.cfg.spaces[0]
                    .worktrees
                    .iter()
                    .filter(|w| w.ends_with("pr-7") || w.ends_with("pr-9"))
                    .cloned()
                    .collect();
                assert_eq!(started.len(), 2);
                for wt in started {
                    k.agents.cfg.origins.insert(wt, "Review".into());
                }
                // Seeded, so nothing asks GitHub.
                k.agents
                    .gh_fetched
                    .insert(SideTab::Prs, std::time::Instant::now());
                k.agents.git_spaces.insert(dir.clone());
                k.agents_set_pr_activity(
                    dir.clone(),
                    vec![pr(7, &head), pr(8, &head), pr(9, newer), pr(10, &head)],
                    cx,
                );
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                let b = k.agents_bulk_targets();
                let review: Vec<u64> = b.review.iter().map(|(_, a)| a.pr.number).collect();
                assert_eq!(review, vec![8, 9, 10]);
                let key = kyde_config::agents::pr_key(&dir, 7);
                assert_eq!(k.agents.cfg.pr_acted[&key].reviewed_head, head);
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(&wts);
    }

    /// Perf guard (CLAUDE.md "Performance regression tests"): the bulk PR button's count is
    /// worked out on every frame, on every tab — over many projects, each with a full list
    /// of PRs and many worktrees, it must stay cheap.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn perf_bulk_count_every_frame(cx: &mut TestAppContext) {
        use kyde_git::github::{PrActivity, PullRequest};
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, _cx| {
                let pr = |number: u64| PrActivity {
                    pr: PullRequest {
                        number,
                        title: "t".into(),
                        url: String::new(),
                        author: "a".into(),
                        head: format!("h{number}"),
                        draft: false,
                    },
                    mine: number.is_multiple_of(2),
                    asked: !number.is_multiple_of(2),
                    head_oid: format!("o{number}"),
                    unresolved: 2,
                    feedback_at: "2026-12-01T10:00:00Z".into(),
                };
                k.agents.cfg.spaces = (0..20)
                    .map(|s| {
                        let path = dir.join(format!("p{s}"));
                        kyde_config::agents::Space {
                            worktrees: (0..30).map(|w| path.join(format!("w{w}"))).collect(),
                            path,
                            ..Default::default()
                        }
                    })
                    .collect();
                for s in &k.agents.cfg.spaces {
                    k.agents.git_spaces.insert(s.path.clone());
                    // Three searches' worth, each capped.
                    k.agents
                        .pr_activity
                        .insert(s.path.clone(), (0..90).map(pr).collect());
                }
                let t = std::time::Instant::now();
                let mut n = 0;
                // A second's worth of frames.
                for _ in 0..120 {
                    n += k.agents_bulk_count();
                }
                let dt = t.elapsed();
                assert_eq!(n, 120 * 20 * 90);
                assert!(
                    dt.as_secs_f32() < 2.0,
                    "120 frames' bulk counts took {dt:?}"
                );
            })
            .unwrap();
    }

    /// A project row's `…` → Pull Requests opens that tab narrowed to the project, unfolded;
    /// going back to Code lifts the narrowing.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_project_row_jumps_to_its_prs(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let other = dir.with_extension("other");
        let _ = std::fs::remove_dir_all(&other);
        std::fs::create_dir_all(&other).unwrap();
        git(&other, &["init", "-q"]);
        let pr = |number| kyde_git::github::PullRequest {
            number,
            title: "t".into(),
            url: String::new(),
            author: "a".into(),
            head: "h".into(),
            draft: false,
        };
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                // The one jumped to starts folded; the other is open.
                k.agents.cfg.spaces = vec![
                    kyde_config::agents::Space {
                        path: dir.clone(),
                        collapsed: true,
                        ..Default::default()
                    },
                    kyde_config::agents::Space {
                        path: other.clone(),
                        ..Default::default()
                    },
                ];
                k.switch_mode(Mode::Agents, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                // Seeded, so nothing asks GitHub.
                k.agents.pr_filter = kyde_git::github::PrFilter::All;
                k.agents
                    .gh_fetched
                    .insert(SideTab::Prs, std::time::Instant::now());
                k.agents.prs.insert(dir.clone(), GhList::Ready(vec![pr(1)]));
                k.agents
                    .prs
                    .insert(other.clone(), GhList::Ready(vec![pr(2)]));
                cx.notify();
            })
            .unwrap();
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();
        let more = vcx
            .debug_bounds("agents-space-more-0")
            .expect("the project row's … button");
        vcx.simulate_click(more.center(), gpui::Modifiers::none());
        handle
            .update(&mut vcx, |k, _w, _cx| {
                let m = k.context_menu.as_mut().expect("the … menu");
                let labels: Vec<String> = m
                    .entries
                    .iter()
                    .filter_map(|e| match e {
                        MenuEntry::Item { label, .. } => Some(label.to_string()),
                        _ => None,
                    })
                    .collect();
                // The jumps and the watch first, then (no groups yet) the project's own
                // entries.
                assert_eq!(
                    labels,
                    [
                        "Issues",
                        "Pull Requests",
                        "CI",
                        "Watch Pull Requests",
                        "New Group…",
                        "Rename…"
                    ]
                );
            })
            .unwrap();
        handle
            .update(&mut vcx, |k, w, cx| {
                if let Some(m) = k.context_menu.as_mut() {
                    m.hl = Some(1);
                }
                k.menu_confirm(&MenuConfirm, w, cx);
            })
            .unwrap();
        vcx.run_until_parked();
        handle
            .update(&mut vcx, |k, _w, _cx| {
                assert!(k.agents.side_tab == SideTab::Prs);
                assert_eq!(k.agents.gh_scope.as_ref(), Some(&dir));
                assert!(!k.agents.cfg.spaces[0].collapsed);
            })
            .unwrap();
        // Its PR is listed (unfolded); the other project's isn't. (Neither row was ever drawn
        // before — gpui keeps a selector's bounds once it has been.)
        assert!(vcx.debug_bounds("agents-pr-0").is_some());
        assert!(vcx.debug_bounds("agents-pr-10000").is_none());
        handle
            .update(&mut vcx, |k, _w, cx| k.agents_show_tab(SideTab::Code, cx))
            .unwrap();
        handle
            .update(&mut vcx, |k, _w, _cx| assert!(k.agents.gh_scope.is_none()))
            .unwrap();
    }

    /// Launching with no path reopens the most recent project that still exists.
    #[test]
    fn launch_reopens_the_last_project_that_still_exists() {
        let gone = std::env::temp_dir().join("kyde-no-such-project-dir");
        let here = std::env::temp_dir();
        assert_eq!(last_project(&[gone.clone(), here.clone()]), Some(here));
        assert_eq!(last_project(&[gone]), None);
    }

    /// Dragging a worktree row onto another moves it there (and the project's own checkout
    /// stays first) — through real mouse events on the rendered sidebar.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_drag_reorders_worktrees(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(&dir)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .output()
                .unwrap();
        };
        let (a, b) = (dir.with_extension("wta"), dir.with_extension("wtb"));
        git(&["worktree", "add", "-q", "-b", "wta", a.to_str().unwrap()]);
        git(&["worktree", "add", "-q", "-b", "wtb", b.to_str().unwrap()]);
        // As git lists them (macOS temp dirs resolve under /private).
        let (a, b) = (a.canonicalize().unwrap(), b.canonicalize().unwrap());
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.command = "true".into();
                k.agents.cfg.spaces = vec![kyde_config::agents::Space {
                    path: dir.clone(),
                    worktrees: vec![a.clone(), b.clone()],
                    ..Default::default()
                }];
                k.switch_mode(Mode::Agents, cx);
            })
            .unwrap();
        cx.run_until_parked();
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();
        let name = |p: &std::path::Path| p.file_name().unwrap().to_string_lossy().into_owned();
        let sel_b: &'static str = Box::leak(format!("agents-wt-{}", name(&b)).into_boxed_str());
        let sel_a: &'static str = Box::leak(format!("agents-wt-{}", name(&a)).into_boxed_str());
        let rb = vcx
            .debug_bounds(sel_b)
            .expect("worktree b's row is on screen");
        let ra = vcx
            .debug_bounds(sel_a)
            .expect("worktree a's row is on screen");
        let none = gpui::Modifiers::none();
        vcx.simulate_mouse_down(rb.center(), gpui::MouseButton::Left, none);
        let step = gpui::point(rb.center().x, rb.center().y - gpui::px(8.0));
        vcx.simulate_mouse_move(step, gpui::MouseButton::Left, none);
        vcx.simulate_mouse_move(ra.center(), gpui::MouseButton::Left, none);
        let state = handle
            .update(&mut vcx, |k, _w, _cx| {
                k.agents.drag.as_ref().map(|d| (d.active, d.over.clone()))
            })
            .unwrap();
        assert_eq!(
            state,
            Some((true, Some(DropOver::Path(a.clone())))),
            "dragging b over a"
        );
        vcx.simulate_mouse_up(ra.center(), gpui::MouseButton::Left, none);
        handle
            .update(&mut vcx, |k, _w, _cx| {
                assert_eq!(k.agents.cfg.spaces[0].worktrees, vec![b.clone(), a.clone()]);
            })
            .unwrap();
        // The project's own checkout drags too: down past both.
        vcx.run_until_parked();
        let sel_main: &'static str =
            Box::leak(format!("agents-wt-{}", name(&dir)).into_boxed_str());
        let rm = vcx.debug_bounds(sel_main).expect("the checkout's row");
        let ra = vcx.debug_bounds(sel_a).expect("a's row");
        vcx.simulate_mouse_down(rm.center(), gpui::MouseButton::Left, none);
        let step = gpui::point(rm.center().x, rm.center().y + gpui::px(8.0));
        vcx.simulate_mouse_move(step, gpui::MouseButton::Left, none);
        vcx.simulate_mouse_move(ra.center(), gpui::MouseButton::Left, none);
        vcx.simulate_mouse_up(ra.center(), gpui::MouseButton::Left, none);
        handle
            .update(&mut vcx, |k, _w, _cx| {
                assert_eq!(
                    k.agents.cfg.spaces[0].rows(),
                    vec![b.clone(), a.clone(), dir.clone()]
                );
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    /// Project groups, through real mouse events on the sidebar: a group's header drags above
    /// another group's, a project dropped on a group's header joins that group, and folding
    /// the group hides its projects (the ungrouped project below moves up).
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_groups_drag_and_fold(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let (loose, tail) = (dir.with_extension("loose"), dir.with_extension("tail"));
        std::fs::create_dir_all(&loose).unwrap();
        std::fs::create_dir_all(&tail).unwrap();
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.command = "true".into();
                let work = k.agents.cfg.add_group("Work");
                k.agents.cfg.add_group("Personal");
                k.agents.cfg.spaces = vec![
                    kyde_config::agents::Space {
                        path: dir.clone(),
                        group: Some(work),
                        ..Default::default()
                    },
                    kyde_config::agents::Space {
                        path: loose.clone(),
                        ..Default::default()
                    },
                    kyde_config::agents::Space {
                        path: tail.clone(),
                        ..Default::default()
                    },
                ];
                k.switch_mode(Mode::Agents, cx);
            })
            .unwrap();
        cx.run_until_parked();
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();
        let sel = |what: &str, p: &std::path::Path| -> &'static str {
            let name = p.file_name().unwrap().to_string_lossy();
            Box::leak(format!("agents-{what}-{name}").into_boxed_str())
        };
        let none = gpui::Modifiers::none();
        let drag = |vcx: &mut gpui::VisualTestContext, from: &'static str, to: &'static str| {
            let f = vcx.debug_bounds(from).expect(from);
            let t = vcx.debug_bounds(to).expect(to);
            vcx.simulate_mouse_down(f.center(), gpui::MouseButton::Left, none);
            let step = gpui::point(f.center().x, f.center().y + gpui::px(8.0));
            vcx.simulate_mouse_move(step, gpui::MouseButton::Left, none);
            vcx.simulate_mouse_move(t.center(), gpui::MouseButton::Left, none);
            vcx.simulate_mouse_up(t.center(), gpui::MouseButton::Left, none);
            vcx.run_until_parked();
        };
        // Personal (id 2) up above Work (id 1); then the ungrouped project into Work.
        drag(&mut vcx, "agents-group-2", "agents-group-1");
        drag(&mut vcx, sel("space", &loose), "agents-group-1");
        handle
            .update(&mut vcx, |k, _w, _cx| {
                let ids: Vec<u32> = k.agents.cfg.groups.iter().map(|g| g.id).collect();
                assert_eq!(ids, [2, 1], "Personal dragged above Work");
                let s = k
                    .agents
                    .cfg
                    .spaces
                    .iter()
                    .find(|s| s.path == loose)
                    .unwrap();
                assert_eq!(s.group, Some(1), "dropped on Work's header, it joined Work");
            })
            .unwrap();
        // Folding Work hides its projects' rows: the ungrouped project below moves up.
        let y = |vcx: &mut gpui::VisualTestContext| {
            vcx.debug_bounds(sel("space", &tail)).unwrap().top()
        };
        let open = y(&mut vcx);
        let header = vcx.debug_bounds("agents-group-1").unwrap();
        vcx.simulate_click(header.center(), none);
        // Paint the folded sidebar (the click alone doesn't redraw).
        vcx.update(|w, _| w.refresh());
        vcx.run_until_parked();
        assert!(y(&mut vcx) < open, "Work's projects folded away");
        let _ = std::fs::remove_dir_all(&loose);
        let _ = std::fs::remove_dir_all(&tail);
    }

    /// Agents view end-to-end: adding a space opens its default worktree (the folder itself)
    /// with a first agent tab; the cleanup closes an off-screen tab whose agent has quit —
    /// never the one on screen, which it marks finished all the same. Real PTYs.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_space_opens_tab_and_cleanup_spares_visible(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert_eq!(k.agents.selected.as_deref(), Some(dir.as_path()));
                assert_eq!(
                    k.agents.tabs[&dir].tabs.len(),
                    1,
                    "first tab starts on select"
                );
                // A shell tab beside it — it becomes the visible one.
                k.agents_new_tab(dir.clone(), false, None, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                // Both tabs quiet for an hour, seen, with nothing running in their shells.
                let hour_ago = std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_hours(1))
                    .unwrap();
                let mut found = agents::SweepFound::default();
                for t in &mut k.agents.tabs.get_mut(&dir).unwrap().tabs {
                    t.unseen = false;
                    t.last_output = Some(hour_ago);
                    t.last_active = hour_ago;
                    found.at_prompt.push(((dir.clone(), t.spawned_at), true));
                }
                // Auto mode (the default): the off-screen one closes, the visible one is spared.
                assert_eq!(k.agents_apply_sweep(found, false, cx), 1);
                let g = &k.agents.tabs[&dir];
                assert_eq!(g.tabs.len(), 1);
                assert!(!g.tabs[0].agent, "the visible shell tab survived");
                assert!(g.tabs[0].verdict.is_some(), "marked finished, though");
                // …until it prints again.
                let view = g.tabs[0].view.clone();
                k.agents_on_output(&dir, &view, cx);
                assert!(k.agents.tabs[&dir].tabs[0].verdict.is_none());
            })
            .unwrap();
    }

    /// An agent between turns still prints — Claude Code checking for updates, hinting at
    /// `/clear`, repainting after a resize. That isn't work: the tab stays finished and seen,
    /// and its quiet spell runs on. Printing while it reports working counts as before.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_output_at_rest_keeps_a_tab_finished(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                // A second tab takes the screen: the agent's is off it.
                k.agents_new_tab(dir.clone(), false, None, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                let hour_ago = std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_hours(1))
                    .unwrap();
                let t = &mut k.agents.tabs.get_mut(&dir).unwrap().tabs[0];
                assert!(t.agent);
                t.hook = Some((agents::Hook::Done, hour_ago));
                t.prompted = true;
                t.unseen = false;
                t.last_output = Some(hour_ago);
                t.verdict = Some("done".into());
                let view = t.view.clone();
                k.agents_on_output(&dir, &view, cx);
                let t = &mut k.agents.tabs.get_mut(&dir).unwrap().tabs[0];
                assert!(t.verdict.is_some(), "still finished");
                assert!(!t.unseen, "nothing new to look at");
                assert_eq!(t.last_output, Some(hour_ago), "its quiet spell runs on");
                // Back at work, what it prints is news again.
                t.hook = Some((agents::Hook::Working, std::time::Instant::now()));
                k.agents_on_output(&dir, &view, cx);
                let t = &k.agents.tabs[&dir].tabs[0];
                assert!(t.verdict.is_none() && t.unseen);
            })
            .unwrap();
    }

    /// An agent tab's ⌘F finds in just that tab: stepping past its matches (none here) stays
    /// put. ⌘⇧F widens it to every worktree's tabs: the step then shows the worktree whose tab
    /// has one, its find carried over with the keyboard in its box — and with no other tab to
    /// go on to, the next step wraps in place. Across worktrees it looks in just your messages;
    /// a shell's tab, with none of them, it searches whole.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_find_in_all_worktrees_steps_into_the_next(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let other = dir.with_extension("other");
        std::fs::create_dir_all(&other).unwrap();
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.agents.cfg.setup_done = true; // past the first-run setup, tabs take focus
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(other.clone(), cx);
                k.agents_add_space(dir.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        let (here, there) = handle
            .update(cx, |k, _w, cx| {
                let (here, there) = (
                    k.agents.tabs[&dir].tabs[0].view.clone(),
                    k.agents.tabs[&other].tabs[0].view.clone(),
                );
                // A message you sent, as Claude Code echoes it: on a row of its own, whether or
                // not its shell's prompt is out yet. Scrolled up into its history, clear of what
                // the shell prints.
                there.read(cx).feed(&format!(
                    "\r\n\x1b[48;2;55;55;55m❯ needle\x1b[49m\r\n{}",
                    "\r\n".repeat(40)
                ));
                (here, there)
            })
            .unwrap();
        cx.refresh().unwrap(); // the selected worktree's tab takes focus
        cx.run_until_parked();
        let window: gpui::AnyWindowHandle = handle.into();
        let act = |cx: &mut TestAppContext, a: Box<dyn gpui::Action>| {
            cx.update_window(window, |_, w, cx| w.dispatch_action(a, cx))
                .unwrap();
            cx.refresh().unwrap();
            cx.run_until_parked();
        };
        act(cx, Box::new(TerminalFind));
        cx.simulate_input(window, "needle");
        let needle = |mine| terminal::FindQuery {
            text: "needle".into(),
            mine,
        };
        let tab = Some((needle(false), terminal::FindScope::Tab));
        let all = Some((needle(true), terminal::FindScope::All));
        assert_eq!(
            handle
                .read_with(cx, |_, cx| here.read(cx).find_query())
                .unwrap(),
            tab
        );
        act(cx, Box::new(FindNext));
        handle
            .read_with(cx, |k, _| {
                assert_eq!(
                    k.agents.selected.as_deref(),
                    Some(dir.as_path()),
                    "⌘F: this tab"
                );
            })
            .unwrap();
        act(cx, Box::new(FindInFiles));
        assert_eq!(
            handle
                .read_with(cx, |_, cx| here.read(cx).find_query())
                .unwrap(),
            all
        );
        handle
            .update(cx, |_k, w, cx| w.dispatch_action(Box::new(FindNext), cx))
            .unwrap();
        cx.refresh().unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, w, cx| {
                assert_eq!(k.agents.selected.as_deref(), Some(other.as_path()));
                assert_eq!(there.read(cx).find_query(), all);
                assert_eq!(here.read(cx).find_query(), None, "it left this tab");
                let tab = there.read(cx).handle();
                assert!(
                    tab.contains_focused(w, cx) && !tab.is_focused(w),
                    "the keyboard is in its find box"
                );
                w.dispatch_action(Box::new(FindNext), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert_eq!(k.agents.selected.as_deref(), Some(other.as_path()));
                assert_eq!(there.read(cx).find_query(), all, "wrapped in place");
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(&other);
    }

    /// The Agents ⊕'s Continue Cloud Session ▸ lists the git projects. Picking one makes a
    /// fresh worktree of it on no branch of its own (teleport checks the session's branch out
    /// there) with one agent tab, marked as teleported, whose shell runs `<start command>
    /// --teleport`.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_continue_cloud_session_opens_a_teleport_tab(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                // Writes what it's given where it runs, instead of starting a real agent.
                k.agents.cfg.command = "echo >start-line".into();
                k.agents.cfg.setup_done = true;
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, w, cx| {
                k.open_menu(gpui::point(px(6.0), px(500.0)), MenuTarget::AgentsAdd, cx);
                let m = k.context_menu.as_ref().expect("menu open");
                let Some(MenuEntry::Submenu { label, items, .. }) = m.entries.last() else {
                    panic!("Continue Cloud Session ▸ is the ⊕ menu's last row");
                };
                assert_eq!(label.as_ref(), "Continue Cloud Session");
                let [MenuEntry::Item { label, run, .. }] = items.as_slice() else {
                    panic!("one item per git project");
                };
                assert_eq!(
                    Some(label.as_ref()),
                    dir.file_name().and_then(|n| n.to_str())
                );
                let run = run.clone();
                k.close_menu(cx);
                run(k, w, cx);
            })
            .unwrap();
        cx.run_until_parked();
        let wt = handle
            .read_with(cx, |k, _| {
                let space = k.agents.cfg.spaces.iter().find(|s| s.path == dir).unwrap();
                let [wt] = space.worktrees.as_slice() else {
                    panic!("one new worktree: {:?}", space.worktrees);
                };
                let tabs = &k.agents.tabs[wt].tabs;
                assert!(
                    tabs.len() == 1 && tabs[0].agent && tabs[0].teleported,
                    "one agent tab, marked as teleported"
                );
                assert!(
                    tabs[0].rc_pending,
                    "Remote Control to turn on once it lands"
                );
                wt.clone()
            })
            .unwrap();
        assert_eq!(
            Repo::discover(&wt).unwrap().current_branch(),
            None,
            "no branch of its own"
        );
        // Its shell takes the line once it's up.
        let line = wt.join("start-line");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !std::fs::read_to_string(&line).is_ok_and(|s| s.contains("--teleport")) {
            assert!(
                std::time::Instant::now() < deadline,
                "it never ran --teleport"
            );
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = std::fs::remove_dir_all(&wt);
    }

    /// A teleported session starts without Remote Control, so it drops out of the Claude app
    /// (#277): once it lands at Claude's empty prompt, Kyde types `/remote-control` into it —
    /// once, as the command toggles. Real PTY.
    #[cfg(all(feature = "terminal", unix))]
    #[gpui::test]
    fn agents_teleported_session_turns_on_remote_control_once(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let id = handle
            .update(cx, |k, _w, cx| {
                // Claude's empty input box, held open by a program in front of the shell.
                k.agents.cfg.command = "printf '\\n❯ '; sleep 30".into();
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
                k.agents_new_tab(dir.clone(), true, None, cx);
                let t = k
                    .agents
                    .tabs
                    .get_mut(&dir)
                    .unwrap()
                    .tabs
                    .last_mut()
                    .unwrap();
                (t.teleported, t.rc_pending) = (true, true);
                t.id.clone()
            })
            .unwrap();
        let tab = |cx: &mut TestAppContext, f: &dyn Fn(&AgentTab, &gpui::App) -> bool| {
            cx.run_until_parked();
            handle
                .read_with(cx, |k, app| {
                    let t = k.agents.tabs[&dir].tabs.iter().find(|t| t.id == id);
                    t.is_some_and(|t| f(t, app))
                })
                .unwrap()
        };
        let wait =
            |cx: &mut TestAppContext, what: &str, f: &dyn Fn(&AgentTab, &gpui::App) -> bool| {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
                while !tab(cx, f) {
                    assert!(std::time::Instant::now() < deadline, "never {what}");
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            };
        wait(cx, "showed the empty box", &|t, app| {
            t.view.read(app).claude_box_empty() == Some(true)
        });
        let ready = |id: &str| HookRead {
            wt: dir.clone(),
            id: id.to_string(),
            state: Some((
                std::time::SystemTime::now(),
                Some(agents::HookReport {
                    hook: agents::Hook::Ready,
                    session: Some("s1".into()),
                    cwd: None,
                    transcript: None,
                    background: None,
                    woken: None,
                    model: None,
                }),
            )),
            moved: None,
            wrote: None,
            subs: None,
            session: None,
            follow: None,
            model: None,
        };
        handle
            .update(cx, |k, _w, cx| k.agents_apply_hooks(vec![ready(&id)], cx))
            .unwrap();
        wait(cx, "typed /remote-control", &|t, app| {
            !t.rc_pending && t.view.read(app).tail_text(5).contains("/remote-control")
        });
        // The next report types nothing more.
        handle
            .update(cx, |k, _w, cx| k.agents_apply_hooks(vec![ready(&id)], cx))
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(tab(cx, &|t, app| t
            .view
            .read(app)
            .tail_text(5)
            .matches("/remote-control")
            .count()
            == 1));
    }

    /// Scratch: a new scratch tab gets a folder of its own — a row under Scratch, its agent
    /// started; closing that tab drops the row and the (empty) folder. Real PTYs.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_scratch_row_lives_as_long_as_its_tab(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_new_scratch(cx);
            })
            .unwrap();
        cx.run_until_parked();
        let wt = handle
            .update(cx, |k, _w, cx| {
                let wt = k.agents.selected.clone().unwrap();
                assert!(k.agents.cfg.is_scratch(&wt) && wt.is_dir());
                assert_eq!(k.agents.tabs[&wt].tabs.len(), 1, "its agent starts");
                k.agents_close_tab(&wt, 0, cx);
                assert!(!k.agents.cfg.is_scratch(&wt), "the row goes with its tab");
                wt
            })
            .unwrap();
        cx.run_until_parked();
        assert!(!wt.exists(), "and so does its empty folder");
    }

    /// The Clean Up window's pass ticks the tabs it finds finished — in the main checkout too,
    /// which has no worktree to remove, and the one on screen — without closing them;
    /// confirming the window closes them.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_cleanup_window_closes_finished_tabs(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                k.agents_new_tab(dir.clone(), false, None, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                let hour_ago = std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_hours(1))
                    .unwrap();
                let mut found = agents::SweepFound::default();
                for t in &mut k.agents.tabs.get_mut(&dir).unwrap().tabs {
                    t.unseen = false;
                    t.last_output = Some(hour_ago);
                    t.last_active = hour_ago;
                    found.at_prompt.push(((dir.clone(), t.spawned_at), true));
                }
                assert_eq!(
                    k.agents_apply_sweep(found, true, cx),
                    0,
                    "the window never auto-closes"
                );
                assert_eq!(k.agents.tabs[&dir].tabs.len(), 2);
                assert_eq!(k.agents.cleanup_tabs.len(), 2, "both ticked");
                k.agents_clean_up_checked(cx);
                let left = k.agents.tabs.get(&dir).map_or(0, |g| g.tabs.len());
                assert_eq!(left, 0, "confirmed: both closed");
            })
            .unwrap();
    }

    /// The Clean Up window's approved pull requests: the ones with something to look at first
    /// come unticked, only Merge merges (never the window's own button), and one GitHub
    /// refuses says why.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_cleanup_merges_only_the_ticked_approved_prs(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
                let failing = kyde_git::github::ApprovedPr {
                    checks: "FAILURE".into(),
                    ..approved_pr(3, "Red")
                };
                let stacked = kyde_git::github::ApprovedPr {
                    into_default: false,
                    ..approved_pr(4, "Stacked")
                };
                let found = vec![
                    approved_pr(1, "One"),
                    approved_pr(2, "Two"),
                    failing,
                    stacked,
                    approved_pr(5, "Unpushed"),
                ];
                k.agents_set_approved(vec![(dir.clone(), Ok(found))], cx);
                // The git state is read after the list lands: #5's branch has more to push.
                k.agents.branches.insert(dir.clone(), "branch-5".into());
                let ahead = agents::WtGit {
                    ahead: 1,
                    ..Default::default()
                };
                k.agents.git.insert(dir.clone(), ahead);
                let in_step = |k: &Kyde, step: MergeStep| {
                    let rows = k.agents.approved.rows.iter();
                    rows.filter(|r| r.merge == step)
                        .map(|r| r.pr.pr.number)
                        .collect::<Vec<_>>()
                };
                k.agents_clean_up_checked(cx);
                assert_eq!(in_step(k, MergeStep::Offered), [1, 2, 3, 4, 5]);

                k.agents_merge_approved(cx);
                assert_eq!(in_step(k, MergeStep::Queued), [1, 2]);
                k.agents_merge_step(&dir, 1, MergeStep::Merged, cx);
                k.agents_merge_step(&dir, 2, MergeStep::Refused("conflicts".into()), cx);
                assert_eq!(
                    k.agents.note.as_deref(),
                    Some("Merged 1 pull request · Couldn't merge #2: conflicts")
                );
            })
            .unwrap();
    }

    /// A worktree with nothing uncommitted or unpushed isn't finished while its agent is
    /// still on the task between turns (an open PR, your next prompt): its × asks, and the
    /// Clean Up window doesn't tick it — until the cleanup finds its tab finished.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_cleanup_keeps_a_worktree_whose_agent_isnt_finished(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let wt = dir.with_extension("task");
        git(
            &dir,
            &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "task"],
        );
        // Its branch is on the remote: nothing to push.
        git(&dir, &["update-ref", "refs/remotes/origin/task", "HEAD"]);
        let wt = wt.canonicalize().unwrap();
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
                k.agents.cfg.spaces[0].worktrees.push(wt.clone());
                k.agents_new_tab(wt.clone(), true, None, cx);
                // Off screen: the checkout is the one shown.
                k.agents_select(dir.clone(), cx);
                k.agents.git.insert(wt.clone(), agents::WtGit::default());
                k.agents_confirm_remove(dir.clone(), wt.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert!(k.remove_wt_win.is_some(), "its agent isn't finished: asks");
                k.agents.removing = None;
                k.close_modal_window(ModalKind::RemoveWorktree, cx);
                // The Clean Up window's pass finds the tab finished: its agent quit an hour ago.
                let mut found = agents::SweepFound::default();
                let t = &mut k.agents.tabs.get_mut(&wt).unwrap().tabs[0];
                t.unseen = false;
                t.shown = agents::AgentState::Idle;
                t.last_active = std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_hours(1))
                    .unwrap();
                t.last_output = Some(t.last_active);
                found.at_prompt.push(((wt.clone(), t.spawned_at), true));
                assert!(!k.agents.cleanup_checked.contains(&wt));
                k.agents_apply_sweep(found, true, cx);
                assert!(k.agents.cleanup_checked.contains(&wt), "now it's ticked");
            })
            .unwrap();
    }

    /// A worktree a background agent's work reaches isn't finished while that agent is at
    /// work (#251) — though the agent is shown in another worktree and no tab is open in
    /// this one: the Clean Up window doesn't tick it.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_cleanup_keeps_a_worktree_a_background_agent_uses(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let wt = dir.with_extension("task");
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
                k.agents.cfg.spaces[0].worktrees.push(wt.clone());
                k.agents_new_tab(dir.clone(), true, None, cx);
                // Nothing uncommitted, nothing to push, no tab of its own: finished.
                k.agents.git.insert(wt.clone(), agents::WtGit::default());
                assert!(k.agents_finished_worktrees().contains(&wt));
                // The checkout's tab sends an agent that reads there by path.
                k.agents.tabs.get_mut(&dir).unwrap().tabs[0].subs = vec![agents::SubAgent {
                    id: "a1".into(),
                    worktree: Some(dir.clone()),
                    uses: vec![dir.clone(), wt.clone()],
                    what: "Research".into(),
                    steps: Vec::new(),
                    at: std::time::SystemTime::now(),
                }];
                assert!(!k.agents_finished_worktrees().contains(&wt));
            })
            .unwrap();
    }

    /// A worktree removed outside Kyde while a tab kept its row (its agent ran `git worktree
    /// remove`) has nothing left to lose: the Clean Up window ticks it, rather than waiting on
    /// git state it can never read — or on that agent, back at its prompt with no folder to
    /// work in. One at work, or whose last reply you haven't read, still keeps the row.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_cleanup_ticks_a_worktree_whose_folder_is_gone(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let wt = dir.with_extension("gone");
        std::fs::create_dir(&wt).unwrap();
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
                k.agents.cfg.spaces[0].worktrees.push(wt.clone());
                k.agents_new_tab(wt.clone(), true, None, cx);
                std::fs::remove_dir(&wt).unwrap();
                let (_, g) = agents::read_git(&wt, None).expect("a gone folder still reads");
                k.agents.git.insert(wt.clone(), g);
                let mut ticked = |shown| {
                    k.agents.tabs.get_mut(&wt).unwrap().tabs[0].shown = shown;
                    k.agents_finished_worktrees().contains(&wt)
                };
                assert!(ticked(agents::AgentState::Idle), "at its prompt");
                assert!(!ticked(agents::AgentState::Working), "at work");
                assert!(!ticked(agents::AgentState::Unseen), "reply not read yet");
                k.agents.tabs.remove(&wt);
                assert!(k.agents_finished_worktrees().contains(&wt), "no tab");
            })
            .unwrap();
    }

    /// A worktree removed under its agent (another one ran `git worktree remove`) keeps its row
    /// while that agent runs: the row says the folder is gone rather than ticking it as clean,
    /// and a new tab there opens in the project's own checkout (a shell started in a missing
    /// folder lands in `/`), beside the tabs that one had at the last quit.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_new_tab_on_a_gone_worktree_opens_in_its_project(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let wt = dir.with_extension("removed");
        git(
            &dir,
            &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "gone"],
        );
        let wt = wt.canonicalize().unwrap();
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.agents.cfg.spaces = vec![kyde_config::agents::Space {
                    path: dir.clone(),
                    worktrees: vec![wt.clone()],
                    ..Default::default()
                }];
                let shell = kyde_config::agents::SavedTab::default();
                k.agents.cfg.tabs.insert(dir.clone(), vec![shell]);
                k.switch_mode(Mode::Agents, cx);
                k.agents_new_tab(wt.clone(), true, None, cx);
                k.agents_select(wt.clone(), cx);
            })
            .unwrap();
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("agents-folder-gone").is_none());

        git(
            &dir,
            &["worktree", "remove", "--force", wt.to_str().unwrap()],
        );
        let (_, g) = agents::read_git(&wt, None).expect("a gone folder still reads");
        assert!(!g.settled(), "no ✓ for a folder that isn't there");
        handle
            .update(&mut vcx, |k, _w, cx| {
                k.agents.git.insert(wt.clone(), g);
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("agents-folder-gone").is_some());

        handle
            .update(&mut vcx, |k, _w, cx| {
                k.agents_new_tab_here(cx);
                assert_eq!(k.agents.tabs[&wt].tabs.len(), 1);
                let home: Vec<bool> = k.agents.tabs[&dir].tabs.iter().map(|t| t.agent).collect();
                assert_eq!(home, [false, true], "its saved shell, then the new agent");
                assert_eq!(k.agents.selected.as_ref(), Some(&dir), "and you with it");
            })
            .unwrap();
    }

    /// A restarted agent (`ky agent restart`, #252) takes its old tab's place in the strip:
    /// same spot, same name, and shown if that tab was.
    #[cfg(all(feature = "terminal", unix))]
    #[gpui::test]
    fn agents_restarted_tab_takes_its_old_tabs_place(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
                for _ in 0..3 {
                    k.agents_new_tab(dir.clone(), true, None, cx);
                }
                let g = k.agents.tabs.get_mut(&dir).unwrap();
                let ids: Vec<String> = g.tabs.iter().map(|t| t.id.clone()).collect();
                // The first tab, on screen, restarts. The last one plays the agent that took
                // over (as the host scan adopts it: at the end of the strip).
                let (old, heir) = (ids[0].clone(), ids[ids.len() - 1].clone());
                g.tabs[0].name = Some("Fix login".into());
                g.active = 0;
                let moved = agent_host::Moved {
                    id: heir.clone(),
                    to: dir.clone(),
                    space: dir.clone(),
                };
                k.agents_hand_over(Some(moved), &old, cx);
                let g = &k.agents.tabs[&dir];
                let now: Vec<&String> = g.tabs.iter().map(|t| &t.id).collect();
                let mut want: Vec<&String> = ids[..ids.len() - 1].iter().collect();
                want[0] = &heir;
                assert_eq!(now, want);
                assert_eq!(
                    (g.active, g.tabs[0].name.as_deref()),
                    (0, Some("Fix login"))
                );
            })
            .unwrap();
    }

    /// A worktree whose pull request is merged is safe to close once nothing of it is left:
    /// its commits are in the merge (git still counts them unpushed — the merge deleted the
    /// remote branch) and its one untracked file is main's own copy, so its × removes it
    /// unasked. A commit made after the merge is leftover work: its × asks.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_merged_worktree_is_safe_to_close_unless_work_is_left(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let wt = dir.with_extension("merged");
        git(
            &dir,
            &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "task"],
        );
        let wt = wt.canonicalize().unwrap();
        // The remote mainline has a generated file the branch forked before.
        std::fs::write(dir.join("gen.md"), "generated\n").unwrap();
        git(&dir, &["add", "gen.md"]);
        git(&dir, &["commit", "-qm", "gen"]);
        git(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let commit = |file: &str| {
            std::fs::write(wt.join(file), "work\n").unwrap();
            git(&wt, &["add", file]);
            git(&wt, &["commit", "-qm", file]);
        };
        commit("pr.txt");
        let head = std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&wt)
            .output()
            .unwrap();
        let merged_at = String::from_utf8(head.stdout).unwrap().trim().to_string();
        commit("later.txt");
        // The dev server writes the same generated file here, untracked.
        std::fs::write(wt.join("gen.md"), "generated\n").unwrap();
        handle
            .update(cx, |k, _w, cx| {
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
                k.agents.cfg.spaces[0].worktrees.push(wt.clone());
                k.agents.branches.insert(wt.clone(), "task".into());
                let heads = [("task".to_string(), merged_at.clone())].into();
                k.agents
                    .merged
                    .insert(dir.clone(), (std::time::Instant::now(), heads));
                let (_, g) = agents::read_git(&wt, Some(&merged_at)).unwrap();
                let left = agents::WtGit {
                    ahead: 1,
                    same: 1,
                    ..agents::WtGit::default()
                };
                assert_eq!(g, left, "only the commit made since the merge is left");
                k.agents.git.insert(wt.clone(), g);
                k.agents_confirm_remove(dir.clone(), wt.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert!(k.remove_wt_win.is_some(), "leftover work: asks");
                k.agents.removing = None;
                k.close_modal_window(ModalKind::RemoveWorktree, cx);
            })
            .unwrap();
        // Without that commit, everything here is in the merge.
        git(&wt, &["reset", "-q", "--hard", "HEAD~1"]);
        handle
            .update(cx, |k, _w, cx| {
                let (_, g) = agents::read_git(&wt, Some(&merged_at)).unwrap();
                let done = agents::WtGit {
                    landed: true,
                    same: 1,
                    in_pr: true,
                    ..agents::WtGit::default()
                };
                assert_eq!(g, done);
                k.agents.git.insert(wt.clone(), g);
                k.agents_confirm_remove(dir.clone(), wt.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert!(!wt.exists(), "safe to close: removed without asking");
    }

    /// A project's merged pull requests are re-read sooner while one of its worktrees has
    /// everything pushed and no merged pull request yet — the row a merge is about to mark —
    /// and at the usual pace again once it has its mark.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_merged_is_reread_sooner_for_a_worktree_awaiting_its_merge(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let wt = dir.with_extension("task");
        handle
            .update(cx, |k, _w, cx| {
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
                let every = |k: &Kyde| k.agents_merged_every(&k.agents.cfg.spaces[0]);
                let usual = every(k);
                k.agents.cfg.spaces[0].worktrees.push(wt.clone());
                k.agents.branches.insert(wt.clone(), "task".into());
                k.agents.git.insert(wt.clone(), agents::WtGit::default());
                assert!(every(k) < usual, "pushed, not merged yet: asked sooner");
                let heads = [("task".to_string(), "abc123".to_string())].into();
                k.agents
                    .merged
                    .insert(dir.clone(), (std::time::Instant::now(), heads));
                assert_eq!(every(k), usual, "merged: nothing left to wait for");
            })
            .unwrap();
    }

    /// Once its PR is merged, a worktree whose agent sits at its prompt is finished — without
    /// waiting out the quiet spell the cleanup needs before judging the tab (opening the
    /// worktree resumes its session, which restarts that spell), and without you having
    /// looked at what it last said.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_cleanup_ticks_a_merged_worktree_whose_agent_is_at_its_prompt(
        cx: &mut TestAppContext,
    ) {
        let (handle, dir) = boot(cx);
        let wt = dir.with_extension("task");
        git(
            &dir,
            &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "task"],
        );
        git(&dir, &["update-ref", "refs/remotes/origin/task", "HEAD"]);
        let wt = wt.canonicalize().unwrap();
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
                k.agents.cfg.spaces[0].worktrees.push(wt.clone());
                k.agents_new_tab(wt.clone(), true, None, cx);
                k.agents_select(dir.clone(), cx);
                k.agents.git.insert(wt.clone(), agents::WtGit::default());
                k.agents.branches.insert(wt.clone(), "task".into());
                // Just resumed: at its prompt, too fresh for the cleanup to judge.
                let t = &mut k.agents.tabs.get_mut(&wt).unwrap().tabs[0];
                t.unseen = false;
                t.shown = agents::AgentState::Idle;
                t.last_active = std::time::Instant::now();
                let mut found = agents::SweepFound::default();
                found.at_prompt.push(((wt.clone(), t.spawned_at), false));
                // Its PR is merged (the git refresh learned where).
                let heads = [("task".to_string(), "abc123".to_string())].into();
                k.agents
                    .merged
                    .insert(dir.clone(), (std::time::Instant::now(), heads));
                k.agents_apply_sweep(found, true, cx);
                assert!(k.agents.tabs[&wt].tabs[0].verdict.is_none(), "not judged");
                assert!(
                    k.agents_finished_worktrees().contains(&wt),
                    "merged: the Clean Up window ticks it"
                );
                // It finished while you were away and you haven't opened it: still ticked.
                let t = &mut k.agents.tabs.get_mut(&wt).unwrap().tabs[0];
                t.unseen = true;
                t.shown = agents::AgentState::Unseen;
                assert!(
                    k.agents_finished_worktrees().contains(&wt),
                    "merged and done, not looked at: the Clean Up window ticks it"
                );
            })
            .unwrap();
    }

    /// A worktree whose pull request is still open says so in the Clean Up window, naming
    /// it — not only that its agent isn't finished, which leaves you guessing why.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_cleanup_names_the_open_pr_a_worktree_waits_on(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let wt = dir.with_extension("task");
        git(
            &dir,
            &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "task"],
        );
        let wt = wt.canonicalize().unwrap();
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
                k.agents.cfg.spaces[0].worktrees.push(wt.clone());
                k.agents_new_tab(wt.clone(), true, None, cx);
                k.agents.git.insert(wt.clone(), agents::WtGit::default());
                k.agents.branches.insert(wt.clone(), "task".into());
                // It finished while you were away, and you haven't looked yet.
                let t = &mut k.agents.tabs.get_mut(&wt).unwrap().tabs[0];
                t.unseen = true;
                t.shown = agents::AgentState::Unseen;
                let pr = kyde_git::github::PullRequest {
                    number: 600,
                    title: "Receipts demos".into(),
                    url: String::new(),
                    author: String::new(),
                    head: "task".into(),
                    draft: false,
                };
                k.agents
                    .open_prs
                    .insert(dir.clone(), [("task".to_string(), pr)].into());
                let (line, ticked, _) = k.agents_wt_cleanup(&wt);
                assert_eq!(
                    line,
                    "PR #600 open — its agent is done — you haven't looked yet"
                );
                assert!(!ticked);
            })
            .unwrap();
    }

    /// A project's own checkout is never removed, so once its branch's PR is merged its
    /// resting tab is what's finished — at once, not after the quiet spell that resuming its
    /// session restarted — and its row carries the merged mark. Work made since the merge
    /// takes both away.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_cleanup_marks_the_own_checkout_once_its_pr_is_merged(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                k.agents.branches.insert(dir.clone(), "task".into());
                let heads = [("task".to_string(), "abc123".to_string())].into();
                k.agents
                    .merged
                    .insert(dir.clone(), (std::time::Instant::now(), heads));
                // Just resumed: at rest, too fresh for the cleanup's other rules.
                let mut sweep = |k: &mut Kyde, in_pr| {
                    let g = agents::WtGit {
                        in_pr,
                        ..agents::WtGit::default()
                    };
                    k.agents.git.insert(dir.clone(), g);
                    let t = &mut k.agents.tabs.get_mut(&dir).unwrap().tabs[0];
                    t.unseen = false;
                    t.shown = agents::AgentState::Idle;
                    t.last_active = std::time::Instant::now();
                    t.last_output = Some(t.last_active);
                    k.agents_apply_sweep(agents::SweepFound::default(), true, cx);
                    k.agents.tabs[&dir].tabs[0].verdict.clone()
                };
                assert_eq!(
                    sweep(k, false),
                    None,
                    "commits since the merge: not finished"
                );
                assert!(!k.agents_home_merged(&dir));
                assert_eq!(
                    sweep(k, true).as_deref(),
                    Some("its pull request is merged")
                );
                assert!(k.agents_home_merged(&dir), "its row gets the merged mark");
            })
            .unwrap();
    }

    /// A pinned worktree is left alone by the cleanup: a tab there the rules would close
    /// stays open, unmarked — until it's unpinned.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_cleanup_spares_a_pinned_worktree(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                // A shell tab beside the agent's: the agent's is off screen, so closable.
                k.agents_new_tab(dir.clone(), false, None, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                let hour_ago = std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_hours(1))
                    .unwrap();
                let quit = |k: &mut Kyde| {
                    let mut found = agents::SweepFound::default();
                    for t in &mut k.agents.tabs.get_mut(&dir).unwrap().tabs {
                        t.unseen = false;
                        t.last_output = Some(hour_ago);
                        t.last_active = hour_ago;
                        found.at_prompt.push(((dir.clone(), t.spawned_at), true));
                    }
                    found
                };
                k.agents_toggle_pin(&dir, cx);
                let found = quit(k);
                assert_eq!(k.agents_apply_sweep(found, false, cx), 0, "pinned: kept");
                let g = &k.agents.tabs[&dir];
                assert!(g.tabs.len() == 2 && g.tabs.iter().all(|t| t.verdict.is_none()));
                k.agents_toggle_pin(&dir, cx);
                let found = quit(k);
                assert_eq!(
                    k.agents_apply_sweep(found, false, cx),
                    1,
                    "unpinned: closed"
                );
            })
            .unwrap();
    }

    /// Closing tabs asks first while one of them isn't done: nothing closes until the "Close
    /// tab?" window is confirmed. Tabs seen as done close at once.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_closing_an_unfinished_tab_asks_first(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                k.agents_new_tab(dir.clone(), true, None, cx);
                k.agents_new_tab(dir.clone(), true, None, cx);
            })
            .unwrap();
        cx.run_until_parked();
        let ids = handle
            .update(cx, |k, _w, cx| {
                let now = std::time::Instant::now();
                let tabs = &mut k.agents.tabs.get_mut(&dir).unwrap().tabs;
                for t in tabs.iter_mut() {
                    t.used = true;
                    t.hook = Some((agents::Hook::Done, now));
                }
                // The middle one is mid-task.
                tabs[1].hook = Some((agents::Hook::Working, now));
                let ids: Vec<String> = tabs.iter().map(|t| t.id.clone()).collect();
                // "Close Tabs to the Right" of the first: one of the two isn't done.
                k.agents_ask_close(ids[1..].to_vec(), cx);
                assert_eq!(k.agents.tabs[&dir].tabs.len(), 3, "nothing closes unasked");
                assert_eq!(k.agents.closing, ids[1..]);
                ids
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert!(k.close_tabs_win.is_some(), "it asked, in a window");
                k.agents_close_confirmed(cx);
                let left: Vec<&String> = k.agents.tabs[&dir].tabs.iter().map(|t| &t.id).collect();
                assert_eq!(left, [&ids[0]], "confirmed: both go");
                // The one left is done: it closes without asking.
                k.agents_ask_close(vec![ids[0].clone()], cx);
                assert!(!k.agents.tabs.contains_key(&dir));
            })
            .unwrap();
    }

    /// A row's "Close Sessions" (a checkout's ×) ends everything open in the worktree and
    /// keeps the row — offered only while something is open there.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_closing_a_rows_sessions_keeps_the_row(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                k.agents_new_tab(dir.clone(), false, None, cx);
                let offered = |k: &Kyde| {
                    k.agents_row_menu(&dir).iter().any(
                        |e| matches!(e, MenuEntry::Item { label, .. } if label == "Close Sessions"),
                    )
                };
                let now = std::time::Instant::now();
                for t in &mut k.agents.tabs.get_mut(&dir).unwrap().tabs {
                    t.hook = Some((agents::Hook::Done, now));
                }
                assert!(k.agents.tabs[&dir].tabs.len() > 1 && offered(k));
                k.agents_close_sessions(&dir, cx);
                assert!(!k.agents.tabs.contains_key(&dir), "every tab closed");
                assert!(
                    k.agents.cfg.spaces.iter().any(|s| s.path == dir),
                    "the row stays"
                );
                assert!(!offered(k), "nothing open: nothing to close");
                // Opening the row again doesn't bring back what you closed.
                k.agents_select(dir.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                assert!(!k.agents.tabs.contains_key(&dir), "closed stays closed");
                // Until you start one there: from then on it opens as any row does.
                k.agents_new_tab(dir.clone(), false, None, cx);
                assert!(!k.agents.closed.contains(&dir));
            })
            .unwrap();
    }

    /// More tabs than the strip has room for: their titles shorten first, then as many as fit
    /// show — the one on screen among them — and the rest wait behind a `▾` whose menu brings
    /// one up.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_tab_strip_overflows_into_a_menu(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        // `n` tabs, all named alike.
        let fill = |k: &mut Kyde, n: usize, cx: &mut Context<Kyde>| {
            while k.agents.tabs.get(&dir).map_or(0, |g| g.tabs.len()) < n {
                k.agents_new_tab(dir.clone(), false, None, cx);
            }
            for t in &mut k.agents.tabs.get_mut(&dir).unwrap().tabs {
                t.name = Some("a tab with a long enough name".into());
            }
        };
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
                fill(k, 2, cx);
            })
            .unwrap();
        // (`debug_bounds` takes a `'static` selector.)
        let tab = |vcx: &mut gpui::VisualTestContext, i: usize| {
            vcx.debug_bounds(format!("agents-tab-{i}").leak())
        };
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("agents-tab-more").is_none(), "two fit");
        let full = vcx.debug_bounds("agents-tab-0").unwrap().size.width;
        handle
            .update(&mut vcx, |k, _w, cx| fill(k, 12, cx))
            .unwrap();
        vcx.run_until_parked();
        let shown: Vec<usize> = (0..12).filter(|&i| tab(&mut vcx, i).is_some()).collect();
        assert!(shown.len() > 1 && shown.len() < 12, "{shown:?}");
        assert!(shown.contains(&11), "the newest tab, on screen, shows");
        let brief = tab(&mut vcx, 11).unwrap().size.width;
        assert!(brief < full - gpui::px(1.0), "not shortened: {brief:?}");
        for i in &shown {
            let w = tab(&mut vcx, *i).unwrap().size.width;
            assert!(
                (w - brief).abs() <= gpui::px(1.0),
                "tab {i} squeezed: {w:?}"
            );
        }
        // The strip is full: past the ▾, + and the shell button, too little room is left
        // for another shortened tab.
        let more = vcx
            .debug_bounds("agents-tab-more")
            .expect("a ▾ for the rest");
        let tools = vcx.debug_bounds("agents-context-toggle").unwrap();
        let spare = tools.left() - more.right() - gpui::px(4.0 * 4.0 + 2.0 * 24.0);
        assert!(
            spare >= gpui::px(0.0) && spare < brief + gpui::px(4.0),
            "{spare:?}"
        );
        vcx.simulate_mouse_down(
            more.center(),
            gpui::MouseButton::Left,
            gpui::Modifiers::none(),
        );
        let hidden = (0..12).find(|i| !shown.contains(i)).unwrap();
        handle
            .update(&mut vcx, |k, window, cx| {
                let entries = k
                    .context_menu
                    .take()
                    .expect("the ▾ opened its menu")
                    .entries;
                assert_eq!(entries.len(), 12 - shown.len(), "one row per hidden tab");
                let Some(MenuEntry::Item { run, .. }) = entries.first() else {
                    panic!("a tab row");
                };
                run(k, window, cx);
                assert_eq!(k.agents.tabs[&dir].active, hidden);
            })
            .unwrap();
        vcx.run_until_parked();
        assert!(
            tab(&mut vcx, hidden).is_some(),
            "picked from the menu, it shows"
        );
    }

    /// Dragging an agent tab onto another moves it there — through real mouse events on the
    /// rendered strip — and the tab on screen stays on screen.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_drag_reorders_tabs(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                k.agents_new_tab(dir.clone(), true, None, cx);
                k.agents_new_tab(dir.clone(), true, None, cx);
            })
            .unwrap();
        cx.run_until_parked();
        let ids = handle
            .update(cx, |k, _w, _cx| {
                let ids: Vec<String> = k.agents.tabs[&dir]
                    .tabs
                    .iter()
                    .map(|t| t.id.clone())
                    .collect();
                assert_eq!(ids.len(), 3);
                ids
            })
            .unwrap();
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        vcx.run_until_parked();
        let from = vcx.debug_bounds("agents-tab-2").expect("the last tab");
        let onto = vcx.debug_bounds("agents-tab-0").expect("the first tab");
        let none = gpui::Modifiers::none();
        vcx.simulate_mouse_down(from.center(), gpui::MouseButton::Left, none);
        let step = gpui::point(from.center().x - gpui::px(8.0), from.center().y);
        vcx.simulate_mouse_move(step, gpui::MouseButton::Left, none);
        vcx.simulate_mouse_move(onto.center(), gpui::MouseButton::Left, none);
        vcx.simulate_mouse_up(onto.center(), gpui::MouseButton::Left, none);
        handle
            .update(&mut vcx, |k, _w, _cx| {
                let g = &k.agents.tabs[&dir];
                let now: Vec<&String> = g.tabs.iter().map(|t| &t.id).collect();
                assert_eq!(now, [&ids[2], &ids[0], &ids[1]]);
                assert_eq!(
                    g.tabs[g.active].id, ids[2],
                    "the dragged tab is still shown"
                );
            })
            .unwrap();
    }

    /// A stopped background agent's tab is finished too (#163): the auto cleanup dismisses
    /// one stopped long enough ago — not one that just stopped — and the Clean Up window
    /// dismisses a ticked one.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_cleanup_dismisses_stopped_background_agents(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| {
                let stopped = |id: &str, at: std::time::SystemTime| agents::DoneSub {
                    sub: agents::SubAgent {
                        id: id.into(),
                        worktree: Some(dir.clone()),
                        uses: Vec::new(),
                        what: "Review the diff".into(),
                        steps: Vec::new(),
                        at,
                    },
                    tab: "t".into(),
                    home: dir.clone(),
                    from: "Review".into(),
                    finished: true,
                };
                let hour_ago = std::time::SystemTime::now()
                    .checked_sub(std::time::Duration::from_hours(1))
                    .unwrap();
                k.agents.done_subs = vec![
                    stopped("old", hour_ago),
                    stopped("new", std::time::SystemTime::now()),
                ];
                // Auto mode (the default): the tab just started, the old background agent goes.
                let found = agents::SweepFound::default();
                assert_eq!(k.agents_apply_sweep(found, false, cx), 1);
                let ids: Vec<_> = k.agents.done_subs.iter().map(|d| &d.sub.id).collect();
                assert_eq!(ids, ["new"]);
                // Ticked in the Clean Up window, confirming dismisses it.
                k.agents.cleanup_subs.insert("new".into());
                k.agents_clean_up_checked(cx);
                assert!(k.agents.done_subs.is_empty());
            })
            .unwrap();
    }

    /// A new agent tab in a worktree with work in it gets Kyde's note for its first prompt;
    /// when its agent then enters another worktree (Claude Code's `EnterWorktree`), the tab
    /// follows it there — and the sidebar with it.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_tab_follows_its_agent_into_a_new_worktree(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx); // uncommitted changes: a busy worktree
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        let id = handle
            .update(cx, |k, _w, cx| {
                k.agents_new_tab(dir.clone(), true, None, cx);
                k.agents.tabs[&dir].tabs.last().unwrap().id.clone()
            })
            .unwrap();
        cx.run_until_parked();
        let note = std::fs::read_to_string(agents::brief_path(&id)).unwrap();
        assert!(note.contains("2 uncommitted files") && note.contains("EnterWorktree"));

        let out = std::process::Command::new("git")
            .args([
                "worktree",
                "add",
                "-q",
                ".claude/worktrees/style",
                "-b",
                "style",
            ])
            .current_dir(&dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap();
        assert!(out.status.success());
        let cwd = dir.join(".claude/worktrees/style");
        let transcript = agents::claude_project_dir(&cwd).unwrap().join("s1.jsonl");
        let report = agents::HookReport {
            hook: agents::Hook::Working,
            session: Some("s1".into()),
            cwd: Some(cwd.clone()),
            transcript: Some(transcript.clone()),
            background: None,
            woken: None,
            model: None,
        };
        let to = agents::moved_worktree(&dir, &dir, Some(&report), None).expect("EnterWorktree'd");
        handle
            .update(cx, |k, _w, cx| {
                let read = HookRead {
                    wt: dir.clone(),
                    id: id.clone(),
                    state: Some((std::time::SystemTime::now(), Some(report))),
                    moved: Some(to.clone()),
                    wrote: None,
                    subs: None,
                    session: Some(to.clone()),
                    follow: None,
                    model: None,
                };
                k.agents_apply_hooks(vec![read], cx);
                assert_eq!(k.agents.tabs[&dir].tabs.len(), 1, "the first tab stays");
                let moved = &k.agents.tabs[&to].tabs;
                assert_eq!((moved.len(), moved[0].id.as_str()), (1, id.as_str()));
                assert_eq!(moved[0].session.as_deref(), Some("s1"));
                assert!(k.agents.cfg.spaces[0].worktrees.contains(&to));
                // It was on screen, so the view went with it.
                assert_eq!(k.agents.selected.as_deref(), Some(to.as_path()));
            })
            .unwrap();
    }

    /// An agent that makes a worktree with `git worktree add` and edits it by path (its
    /// session staying in the checkout): opening the new worktree starts no blank agent of its
    /// own, and once the agent's edit there is reported, its tab follows — through the real
    /// hook files and poll.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_tab_follows_its_agent_into_a_worktree_it_edits(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let id = handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
                k.agents_new_tab(dir.clone(), true, None, cx);
                k.agents.tabs[&dir].tabs.last().unwrap().id.clone()
            })
            .unwrap();
        cx.run_until_parked();
        let wt = dir.with_extension("task");
        git(
            &dir,
            &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "task"],
        );
        let wt = wt.canonicalize().unwrap();
        handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.spaces[0].worktrees.push(wt.clone());
                k.agents_select(wt.clone(), cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(!k.agents.tabs.contains_key(&wt), "no blank agent");
            })
            .unwrap();
        // What Claude Code's hooks write for an Edit there.
        let transcript = agents::claude_project_dir(&dir).unwrap().join("s1.jsonl");
        let edit = |file: std::path::PathBuf| {
            let event = serde_json::json!({
                "hook_event_name": "PostToolUse",
                "tool_name": "Edit",
                "tool_input": { "file_path": file },
                "cwd": dir,
                "transcript_path": transcript,
                "session_id": "s1",
            })
            .to_string();
            std::fs::write(agents::write_path(&id), &event).unwrap();
            std::fs::write(agents::state_path(&id), &event).unwrap();
        };
        let poll = |cx: &mut TestAppContext| {
            handle
                .update(cx, |k, _w, cx| k.agents_poll_hooks(cx))
                .unwrap();
            cx.run_until_parked();
        };
        edit(wt.join("a.txt"));
        poll(cx);
        let tab_in = |k: &Kyde, w: &std::path::Path| {
            k.agents
                .tabs
                .get(w)
                .is_some_and(|g| g.tabs.iter().any(|t| t.id == id))
        };
        handle
            .update(cx, |k, _w, _cx| {
                assert!(
                    tab_in(k, &wt) && !tab_in(k, &dir),
                    "{:?}",
                    k.agents.tabs.keys()
                );
            })
            .unwrap();
        // A scratch file outside the repository doesn't send it back.
        std::thread::sleep(std::time::Duration::from_millis(20)); // a new mtime
        edit(std::env::temp_dir().join("kyde-scratch.md"));
        poll(cx);
        handle
            .update(cx, |k, _w, _cx| assert!(tab_in(k, &wt), "stays"))
            .unwrap();
        let _ = std::fs::remove_dir_all(&wt);
    }

    /// A background agent (subagent) of a tab's session at work in another worktree: the tab
    /// follows it there and stays — its session reporting from home doesn't take it back —
    /// beside the agent's live work; once it finishes, its work stays until dismissed, and the
    /// session writing at home takes the tab back. Through the
    /// real hook files and poll.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn agents_tab_follows_its_background_agent_and_keeps_its_work(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let id = handle
            .update(cx, |k, _w, cx| {
                k.agents.cfg.setup_done = true;
                k.agents.cfg.command = "true".into(); // never launch a real agent in tests
                k.switch_mode(Mode::Agents, cx);
                k.agents_add_space(dir.clone(), cx);
                k.agents_new_tab(dir.clone(), true, None, cx);
                k.agents.tabs[&dir].tabs.last().unwrap().id.clone()
            })
            .unwrap();
        cx.run_until_parked();
        let wt = dir.with_extension("bg");
        git(
            &dir,
            &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "bg"],
        );
        let wt = wt.canonicalize().unwrap();
        handle
            .update(cx, |k, _w, _cx| {
                k.agents.cfg.spaces[0].worktrees.push(wt.clone());
            })
            .unwrap();
        // As the hook writes them: a temp file renamed into place.
        let put = |path: std::path::PathBuf, json: serde_json::Value| {
            std::thread::sleep(std::time::Duration::from_millis(20)); // a new mtime
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, json.to_string()).unwrap();
            std::fs::rename(tmp, path).unwrap();
        };
        let transcript = agents::claude_project_dir(&dir).unwrap().join("s1.jsonl");
        let sub = |event: &str| {
            serde_json::json!({
                "hook_event_name": event, "session_id": "s1", "cwd": dir,
                "transcript_path": transcript, "agent_id": "a1", "agent_type": "general-purpose",
                "tool_name": "Edit", "tool_input": { "file_path": wt.join("a.txt") },
            })
        };
        // Its turn is over; its background agent edits the other worktree — its transcript
        // where Claude Code keeps it, beside the session's.
        let subs = agents::sub_dir(&id);
        let call = serde_json::json!({ "type": "assistant", "message": { "content": [{
            "type": "tool_use", "id": "t1", "name": "Edit",
            "input": { "file_path": wt.join("a.txt"), "old_string": "", "new_string": "x" } }] } });
        put(
            transcript
                .with_extension("")
                .join("subagents/agent-a1.jsonl"),
            call,
        );
        put(subs.join("a1"), sub("PostToolUse"));
        put(subs.join("a1.write"), sub("PostToolUse"));
        put(agents::write_path(&id), sub("PostToolUse")); // an older hook's routing
        let stop = || {
            serde_json::json!({
                "hook_event_name": "Stop", "session_id": "s1", "cwd": dir,
                "transcript_path": transcript, "background_tasks": [{ "id": "a1" }],
            })
        };
        put(agents::state_path(&id), stop());
        let poll = |cx: &mut TestAppContext| {
            handle
                .update(cx, |k, _w, cx| k.agents_poll_hooks(cx))
                .unwrap();
            cx.run_until_parked();
        };
        let tab_in = |k: &Kyde, w: &std::path::Path| {
            k.agents
                .tabs
                .get(w)
                .is_some_and(|g| g.tabs.iter().any(|t| t.id == id))
        };
        poll(cx);
        // Its session reporting from home again doesn't take the tab back.
        put(agents::state_path(&id), stop());
        poll(cx);
        handle
            .update(cx, |k, _w, _cx| {
                assert!(
                    tab_in(k, &wt) && !tab_in(k, &dir),
                    "the tab follows its agent"
                );
                let tab = &k.agents.tabs[&wt].tabs[0];
                assert_eq!(
                    tab.shown,
                    agents::AgentState::Working,
                    "not done while it works on"
                );
                // Its work, from its transcript, paths relative to where it works.
                let steps: Vec<_> = k.agents_subs_in(&wt).map(|(.., s)| &s.steps).collect();
                let edit = agents::Step::Tool {
                    name: "Edit".into(),
                    on: Some("a.txt".into()),
                    note: Some("+1 −0".into()),
                    outcome: None,
                };
                assert_eq!(steps, [&vec![edit]]);
                assert_eq!(k.agents_state(&wt), agents::AgentState::Working);
            })
            .unwrap();
        // It finishes: no longer at work, but its work stays there (and on disk, for a
        // relaunch) until you dismiss it.
        put(subs.join("a1"), sub("SubagentStop"));
        poll(cx);
        let saved = || std::fs::read_to_string(agents::done_path()).unwrap_or_default();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(tab_in(k, &wt), "it stays where the work is");
                assert!(k.agents.tabs[&wt].tabs[0].subs.is_empty());
                let kept: Vec<_> = k
                    .agents_done_in(&wt)
                    .map(|d| (d.finished, d.sub.steps.len()))
                    .collect();
                assert_eq!(kept, [(true, 1)]);
            })
            .unwrap();
        assert!(!subs.join("a1").exists(), "a finished agent's files go");
        assert!(saved().contains("\"a1\""));
        // Its session writing at home takes it back.
        let own = serde_json::json!({
            "hook_event_name": "PostToolUse", "session_id": "s1", "cwd": dir,
            "transcript_path": transcript, "tool_name": "Edit",
            "tool_input": { "file_path": dir.join("app.tsx") },
        });
        put(agents::write_path(&id), own.clone());
        put(agents::state_path(&id), own);
        poll(cx);
        handle
            .update(cx, |k, _w, _cx| {
                // (as git has its path)
                let home = dir.canonicalize().unwrap();
                assert!(tab_in(k, &home) && !tab_in(k, &wt));
            })
            .unwrap();
        handle
            .update(cx, |k, _w, cx| k.agents_dismiss_sub("a1", cx))
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert_eq!(k.agents_done_in(&wt).count(), 0);
            })
            .unwrap();
        assert!(!saved().contains("\"a1\""));
        let _ = std::fs::remove_dir_all(&wt);
    }

    /// Enter is also bound at the app root (`ConfirmKey`). The deeper Terminal binding must win
    /// and relay CR to the PTY instead of letting the root action consume the key.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn terminal_enter_binding_sends_carriage_return(cx: &mut TestAppContext) {
        cx.update(|cx| apply_keymap(cx, &Keymap::default()));
        let routed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let _observer = cx.update(|cx| {
            let routed = routed.clone();
            cx.observe_keystrokes(move |event, _window, _cx| {
                if event
                    .action
                    .as_ref()
                    .is_some_and(|action| action.partial_eq(&TerminalEnter))
                {
                    routed.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            })
        });
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, window, cx| {
                k.act_toggle_terminal(&ToggleTerminal, window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, window, cx| k.focus_active_terminal(window, cx))
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, window, cx| {
                let enter = gpui::Keystroke::parse("enter").expect("valid Enter keystroke");
                window.dispatch_keystroke(enter, cx);
                assert!(k.term.panel.open);
            })
            .unwrap();
        assert!(
            routed.load(std::sync::atomic::Ordering::Relaxed),
            "TerminalEnter must shadow the root ConfirmKey binding"
        );
    }

    /// ⌘C / ⌘V are the file tree's copy / paste at the app root; in a terminal they must be
    /// the terminal's, or copying text out of an agent does nothing. Off macOS the terminal's
    /// are Ctrl+Shift+C / V (Ctrl+C is the shell's interrupt).
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn terminal_copy_paste_beat_the_file_tree_bindings(cx: &mut TestAppContext) {
        cx.update(|cx| apply_keymap(cx, &Keymap::default()));
        let routed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let _observer = cx.update(|cx| {
            let routed = routed.clone();
            cx.observe_keystrokes(move |event, _window, _cx| {
                if let Some(a) = event.action.as_ref() {
                    routed.lock().unwrap().push(a.name().to_string());
                }
            })
        });
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, window, cx| {
                k.act_toggle_terminal(&ToggleTerminal, window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, window, cx| k.focus_active_terminal(window, cx))
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |_k, window, cx| {
                let keys = if cfg!(target_os = "macos") {
                    ["cmd-c", "cmd-v"]
                } else {
                    ["ctrl-shift-c", "ctrl-shift-v"]
                };
                for key in keys {
                    let stroke = gpui::Keystroke::parse(key).expect("valid keystroke");
                    window.dispatch_keystroke(stroke, cx);
                }
            })
            .unwrap();
        let routed = routed.lock().unwrap().clone();
        assert!(
            routed.iter().any(|a| a.ends_with("TerminalCopy"))
                && routed.iter().any(|a| a.ends_with("TerminalPaste")),
            "⌘C / ⌘V in the terminal went to {routed:?}"
        );
    }

    /// Ctrl+letter in a terminal is the shell's on every OS: Ctrl+C interrupts, Ctrl+W rubs out
    /// a word, Ctrl+R searches history. Off macOS the app's own shortcuts are on Ctrl too
    /// (Ctrl+S save, Ctrl+K commit, Ctrl+W close tab, Ctrl+Q quit…), and none may take the key
    /// while a terminal (the panel's, or an agent's) has focus; outside one they still fire.
    /// Resolved against the real keymap for the focused context stack (a live shell would keep
    /// the test's keys as input).
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn terminal_keeps_ctrl_letters_for_the_shell(cx: &mut TestAppContext) {
        for preset in [Preset::WebStorm, Preset::VSCode] {
            let mut km = Keymap::default();
            km.set_preset(preset);
            cx.update(|cx| {
                apply_keymap(cx, &km);
                let stack = |names: &[&str]| -> Vec<gpui::KeyContext> {
                    names
                        .iter()
                        .map(|n| gpui::KeyContext::parse(n).unwrap())
                        .collect()
                };
                let resolve = |key: &str, ctx: &[gpui::KeyContext]| -> Vec<String> {
                    let ks = gpui::Keystroke::parse(key).unwrap();
                    let keymap = cx.key_bindings();
                    let keymap = keymap.borrow();
                    let (bindings, _) = keymap.bindings_for_input(&[ks], ctx);
                    bindings
                        .iter()
                        .map(|b| b.action().name().to_string())
                        .collect()
                };
                for ctx in [
                    stack(&["Kyde", "Terminal"]),
                    stack(&["Kyde", "Agents", "Terminal"]),
                ] {
                    for c in 'a'..='z' {
                        let ran = resolve(&format!("ctrl-{c}"), &ctx);
                        assert!(ran.is_empty(), "Ctrl+{c} in a terminal ran {ran:?}");
                    }
                    let copy = if cfg!(target_os = "macos") {
                        "cmd-c"
                    } else {
                        "ctrl-shift-c"
                    };
                    let ran = resolve(copy, &ctx);
                    assert!(
                        ran.first().is_some_and(|a| a.ends_with("TerminalCopy")),
                        "{ran:?}"
                    );
                    // ⌘F is the terminal's own find, not the editor's / Find in Files…
                    let find = format!("{TERMINAL_MOD}-f");
                    let ran = resolve(&find, &ctx);
                    assert!(
                        ran.first().is_some_and(|a| a.ends_with("TerminalFind")),
                        "{ran:?}"
                    );
                    // …and in its query box Enter / Escape drive the find, not the shell.
                    let mut in_box = ctx.clone();
                    in_box.push(gpui::KeyContext::parse("CodeInput FindBar").unwrap());
                    for (key, action) in [("enter", "FindNext"), ("escape", "CloseFind")] {
                        let ran = resolve(key, &in_box);
                        assert!(ran.first().is_some_and(|a| a.ends_with(action)), "{ran:?}");
                    }
                    // ⌘W / ⌘F there stay the terminal's, not CloseTab / the editor's find, and
                    // its paste goes into the query, not the shell.
                    let term = |k: &str| format!("{TERMINAL_MOD}-{k}");
                    for (key, action) in [
                        (term("w"), "CloseTerminalTab"),
                        (term("f"), "TerminalFind"),
                        ("secondary-f".into(), "TerminalFind"),
                        (term("v"), "::Paste"),
                    ] {
                        let ran = resolve(&key, &in_box);
                        assert!(
                            ran.first().is_some_and(|a| a.ends_with(action)),
                            "{key}: {ran:?}"
                        );
                    }
                }
                if !cfg!(target_os = "macos") {
                    let ran = resolve("ctrl-s", &stack(&["Kyde"]));
                    assert!(
                        ran.first().is_some_and(|a| a.ends_with("SaveFile")),
                        "{ran:?}"
                    );
                }
            });
        }
    }

    /// Off macOS every shortcut is on Ctrl (or Alt), never Super, which the desktop owns (GNOME
    /// and Cinnamon take Super+S, Super+P, Super+V, Super+←/→…), under both presets.
    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    fn shortcuts_bind_ctrl_not_super_off_macos(cx: &mut TestAppContext) {
        for preset in [Preset::WebStorm, Preset::VSCode] {
            let mut km = Keymap::default();
            km.set_preset(preset);
            cx.update(|cx| {
                apply_keymap(cx, &km);
                let bindings = cx.key_bindings();
                let bindings = bindings.borrow();
                for b in bindings.bindings() {
                    assert!(
                        b.keystrokes().iter().all(|k| !k.modifiers().platform),
                        "{} is on Super",
                        b.action().name()
                    );
                }
                let bound = |key: &str, action: &dyn gpui::Action| {
                    let ks = gpui::Keystroke::parse(key).unwrap();
                    cx.all_bindings_for_input(&[ks])
                        .iter()
                        .any(|b| b.action().partial_eq(action))
                };
                assert!(bound("ctrl-s", &SaveFile));
                assert!(bound("ctrl-q", &Quit));
                assert!(bound("ctrl-w", &CloseTab));
                assert!(bound("ctrl-,", &OpenKeymap));
                assert!(bound("ctrl-c", &CopyFiles));
                assert!(bound("ctrl-shift-f", &FindInFiles));
                assert!(bound("f3", &FindNext) && bound("shift-f3", &FindPrev));
                assert!(bound("alt-1", &AgentJump(1)) && !bound("ctrl-1", &AgentJump(1)));
                // Linux: the keys the desktop keeps (Ctrl+Alt+arrows, Ctrl+Alt+L) and the
                // layout-dependent Shift+bracket move to keys every desktop and layout leaves free.
                if cfg!(any(target_os = "linux", target_os = "freebsd")) {
                    assert!(bound("ctrl-pagedown", &AgentTabNext));
                    assert!(bound("ctrl-pageup", &AgentTabPrev));
                    assert!(bound("ctrl-alt-pagedown", &AgentNext));
                    assert!(bound("ctrl-alt-pageup", &AgentPrev));
                    assert!(bound("alt-left", &NavBack) && bound("alt-right", &NavForward));
                    assert!(bound("f9", &SortLines));
                    assert!(!bound("ctrl-alt-left", &NavBack) && !bound("ctrl-alt-l", &SortLines));
                }
                if preset == Preset::WebStorm {
                    assert!(bound("ctrl-shift-o", &GoToFile) && bound("ctrl-k", &DoCommit));
                } else {
                    assert!(bound("ctrl-p", &GoToFile) && bound("ctrl-shift-g", &ModeCommit));
                    assert!(
                        !bound("ctrl-shift-g", &FindPrev),
                        "Commit view keeps its key"
                    );
                }
            });
        }
    }

    /// Off macOS the menu bar's items live behind the title strip's menu button (`chrome`):
    /// File's first and Quit last, Recent Projects as a flyout of the recents, and picking an
    /// item runs the menu bar's own action — in a project window and on the Projects screen.
    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    fn app_menu_holds_the_menu_bar_and_runs_its_actions(cx: &mut TestAppContext) {
        cx.update(|cx| apply_keymap(cx, &Keymap::default()));
        let labels = |entries: &[MenuEntry]| -> Vec<String> {
            entries
                .iter()
                .map(|e| match e {
                    MenuEntry::Item { label, .. } | MenuEntry::Note(label) => label.to_string(),
                    MenuEntry::Submenu { label, .. } => format!("{label} ▸"),
                    MenuEntry::Divider => "—".into(),
                    #[cfg(feature = "terminal")]
                    MenuEntry::Worktree { wt, .. } => wt.display().to_string(),
                })
                .collect()
        };
        // Open the menu, light `item`, press ⏎ in the given window.
        let pick = |cx: &mut TestAppContext, handle: gpui::WindowHandle<Kyde>, item: &str| {
            let item = item.to_string();
            handle
                .update(cx, |k, _w, cx| {
                    k.open_menu(gpui::point(px(6.0), px(36.0)), MenuTarget::AppMenu, cx);
                    let m = k.context_menu.as_mut().expect("menu open");
                    let at = labels(&m.entries).iter().position(|l| *l == item);
                    m.hl = Some(at.expect("item in the menu"));
                })
                .unwrap();
            cx.refresh().unwrap(); // the menu takes focus on its first render
            cx.run_until_parked();
            cx.update_window(handle.into(), |_, window, cx| {
                window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
            })
            .unwrap();
            cx.run_until_parked();
        };

        let (handle, dir) = boot(cx);
        let fps_was = handle
            .update(cx, |k, _w, cx| {
                k.recents.paths = vec![dir.clone()];
                k.open_menu(gpui::point(px(6.0), px(36.0)), MenuTarget::AppMenu, cx);
                let m = k.context_menu.as_ref().expect("menu open");
                assert_eq!(
                    labels(&m.entries),
                    [
                        "Open…",
                        "—",
                        "Recent Projects ▸",
                        "—",
                        "Save As…",
                        views::REVEAL_IN_FILES,
                        "—",
                        "Settings…",
                        "Plugins…",
                        "What's New…",
                        "Toggle FPS Monitor",
                        "—",
                        "Clear Data & Restart…",
                        "—",
                        "Quit Kyde"
                    ]
                );
                let MenuEntry::Submenu { items, .. } = &m.entries[2] else {
                    panic!("Recent Projects is a flyout");
                };
                assert_eq!(labels(items), [projects::name_of(&dir)]);
                k.close_menu(cx);
                k.fps.show
            })
            .unwrap();
        pick(cx, handle, "Toggle FPS Monitor");
        handle
            .update(cx, |k, _w, _cx| {
                assert_ne!(k.fps.show, fps_was, "the menu item ran ToggleFps");
                assert!(k.context_menu.is_none(), "picking an item closes the menu");
            })
            .unwrap();
        pick(cx, handle, "Toggle FPS Monitor"); // put it back (it's remembered)

        // The Projects screen has no project, and its own handlers for the menu's actions.
        let km = Keymap::default();
        let landing = cx.add_window(move |_w, cx| Kyde::new(None, km.clone(), false, cx));
        cx.run_until_parked();
        pick(cx, landing, "Settings…");
        landing
            .update(cx, |k, _w, _cx| {
                assert!(k.settings_win.is_some(), "Settings… opened Settings");
            })
            .unwrap();
    }

    /// Linux's menu bar holds every item of the macOS menu bar (the ☰ menu's), each running
    /// the same action, under File / View / Help.
    #[cfg(target_os = "linux")]
    #[test]
    fn menu_bar_holds_every_menu_bar_item() {
        fn items(menus: Vec<Menu>) -> Vec<(String, String)> {
            fn walk(items: Vec<MenuItem>, out: &mut Vec<(String, String)>) {
                for item in items {
                    match item {
                        MenuItem::Action { name, action, .. } => {
                            out.push((name.to_string(), action.name().to_string()));
                        }
                        MenuItem::Submenu(menu) => walk(menu.items, out),
                        MenuItem::Separator | MenuItem::SystemMenu(_) => {}
                    }
                }
            }
            let mut out = Vec::new();
            for menu in menus {
                walk(menu.items, &mut out);
            }
            out.sort();
            out
        }
        let recents = Recents {
            paths: vec![PathBuf::from("/work/alpha"), PathBuf::from("/work/beta")],
        };
        let bar = menu_bar_menus(&recents);
        let titles: Vec<String> = bar.iter().map(|m| m.name.to_string()).collect();
        assert_eq!(titles, MENU_BAR);
        assert_eq!(items(bar), items(app_menus(&recents)));
    }

    /// Linux's menu bar, through the real keys: F10 opens File under its title with the first
    /// item lit, ← / → walk the menus round (→ steps into Recent Projects first), Alt + a
    /// title's letter opens that menu and again closes it, ⏎ runs the lit item, ⎋ closes. The
    /// pointer opens a menu from its title and, with one open, switches as it crosses another.
    /// Under the ☰ button F10 opens its menu and the Alt letters open nothing; in a terminal
    /// the shell keeps all of them.
    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn menu_bar_works_from_keys_and_pointer(cx: &mut TestAppContext) {
        use kyde_config::window::MenuBar;
        cx.update(|cx| apply_keymap(cx, &Keymap::default()));
        let (handle, dir) = boot(cx);
        let press = |cx: &mut TestAppContext, keys: &str| {
            for k in keys.split(' ') {
                cx.update_window(handle.into(), |_, window, cx| {
                    let ks = gpui::Keystroke::parse(k).expect("valid keystroke");
                    window.dispatch_keystroke(ks, cx);
                })
                .unwrap();
                cx.refresh().unwrap(); // a just-opened menu takes focus on its first render
                cx.run_until_parked();
            }
        };
        // (open menu of the bar, its lit row, its lit flyout row); `None` = no menu open.
        let state = |cx: &mut TestAppContext| {
            handle
                .update(cx, |k, _w, _cx| {
                    k.context_menu
                        .as_ref()
                        .map(|m| (k.open_bar_menu(), m.hl, m.sub_hl))
                })
                .unwrap()
        };
        handle
            .update(cx, |k, w, cx| {
                k.recents.paths = vec![dir.clone()];
                k.chrome.cfg.menu_bar = MenuBar::Bar;
                w.focus(&k.focus_handle);
                cx.notify();
            })
            .unwrap();
        cx.refresh().unwrap();
        cx.run_until_parked();
        let titles = handle
            .update(cx, |k, _w, _cx| k.chrome.menu_titles.borrow().clone())
            .unwrap();
        assert_eq!(titles.len(), MENU_BAR.len(), "every title laid out");

        press(cx, "f10");
        assert_eq!(state(cx), Some((Some(0), Some(0), None)));
        handle
            .update(cx, |k, _w, _cx| {
                let m = k.context_menu.as_ref().expect("menu open");
                assert!(m.at.x == titles[0].left() && m.at.y > titles[0].bottom());
                let labels: Vec<String> = m
                    .entries
                    .iter()
                    .map(|e| match e {
                        MenuEntry::Item { label, .. } | MenuEntry::Note(label) => label.to_string(),
                        MenuEntry::Submenu { label, .. } => format!("{label} ▸"),
                        MenuEntry::Divider => "—".into(),
                        #[cfg(feature = "terminal")]
                        MenuEntry::Worktree { wt, .. } => wt.display().to_string(),
                    })
                    .collect();
                assert_eq!(
                    labels,
                    [
                        "Open…",
                        "—",
                        "Recent Projects ▸",
                        "—",
                        "Save As…",
                        views::REVEAL_IN_FILES,
                        "—",
                        "Settings…",
                        "Plugins…",
                        "—",
                        "Clear Data & Restart…",
                        "—",
                        "Quit Kyde"
                    ]
                );
            })
            .unwrap();
        press(cx, "down right");
        assert_eq!(
            state(cx),
            Some((Some(0), Some(2), Some(0))),
            "→ enters the flyout"
        );
        press(cx, "left");
        assert_eq!(state(cx), Some((Some(0), Some(2), None)), "← leaves it");
        press(cx, "left");
        assert_eq!(
            state(cx),
            Some((Some(2), Some(0), None)),
            "← wraps round to Help"
        );
        press(cx, "right right");
        assert_eq!(state(cx), Some((Some(1), Some(0), None)), "→ → is View");
        press(cx, "escape");
        assert_eq!(state(cx), None);

        press(cx, "alt-h");
        assert_eq!(state(cx), Some((Some(2), Some(0), None)));
        press(cx, "alt-h");
        assert_eq!(state(cx), None, "its letter again closes it");
        let fps_was = handle.update(cx, |k, _w, _cx| k.fps.show).unwrap();
        press(cx, "alt-v enter");
        handle
            .update(cx, |k, _w, _cx| {
                assert_ne!(k.fps.show, fps_was, "View → Toggle FPS Monitor ran");
                assert!(k.context_menu.is_none());
            })
            .unwrap();
        press(cx, "alt-v enter"); // put it back (it's remembered)

        // The pointer: a title opens its menu; with one open, crossing another title switches
        // to it, and a press on the open menu's own title closes it.
        let mut vcx = gpui::VisualTestContext::from_window(handle.into(), cx);
        let none = gpui::Modifiers::none();
        vcx.simulate_click(titles[0].center(), none);
        assert_eq!(state(cx), Some((Some(0), None, None)));
        vcx.simulate_mouse_move(titles[1].center(), None, none);
        assert_eq!(state(cx), Some((Some(1), None, None)));
        vcx.simulate_click(titles[1].center(), none);
        assert_eq!(state(cx), None);

        // Under the ☰ button: F10 opens (and closes) its menu, the letters open nothing.
        handle
            .update(cx, |k, _w, cx| {
                k.chrome.cfg.menu_bar = MenuBar::Button;
                cx.notify();
            })
            .unwrap();
        press(cx, "alt-f");
        assert_eq!(state(cx), None);
        press(cx, "f10");
        handle
            .update(cx, |k, _w, _cx| {
                let m = k.context_menu.as_ref().expect("the ☰ menu");
                assert!(matches!(m.target, MenuTarget::AppMenu) && m.hl == Some(0));
            })
            .unwrap();
        press(cx, "f10");
        assert_eq!(state(cx), None);

        // In a terminal F10 and the Alt letters reach the shell.
        #[cfg(feature = "terminal")]
        cx.update(|cx| {
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            let ctx: Vec<gpui::KeyContext> = ["Kyde", "Terminal"]
                .iter()
                .map(|n| gpui::KeyContext::parse(n).unwrap())
                .collect();
            let ran = |key: &str, ctx: &[gpui::KeyContext]| -> Vec<String> {
                let ks = gpui::Keystroke::parse(key).unwrap();
                let (bindings, _) = keymap.bindings_for_input(&[ks], ctx);
                bindings
                    .iter()
                    .map(|b| b.action().name().to_string())
                    .collect()
            };
            for key in ["f10", "alt-f", "alt-v", "alt-h"] {
                assert!(ran(key, &ctx).is_empty(), "{key} in a terminal ran");
                assert!(!ran(key, &ctx[..1]).is_empty(), "{key} is bound outside it");
            }
        });
    }

    /// File ▸ Save As… on a scratch: the save panel opens in the project, the file lands
    /// where it's pointed, its tab now edits that project file, and the scratch is kept.
    #[gpui::test]
    fn save_as_keeps_a_scratch_as_a_project_file(cx: &mut TestAppContext) {
        let (handle, dir) = boot(cx);
        let scratch = dir.with_extension("scratch.json"); // outside the project, as scratches are
        std::fs::write(&scratch, "{\"a\": 1}\n").unwrap();
        let root = handle
            .update(cx, |k, w, cx| {
                k.mode = Mode::Browse;
                k.open_file(scratch.clone(), cx);
                w.focus(&k.focus_handle);
                k.repo_root.clone().unwrap()
            })
            .unwrap();
        cx.refresh().unwrap(); // the open file's menu actions are listened for from render
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, w, cx| {
            w.dispatch_action(Box::new(SaveFileAs), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.simulate_new_path_selection(|start| {
            assert_eq!(start, root, "the panel opens in the project");
            Some(root.join("kept.json"))
        });
        cx.run_until_parked();
        assert_eq!(
            std::fs::read_to_string(root.join("kept.json")).unwrap(),
            "{\"a\": 1}\n"
        );
        assert!(scratch.exists(), "the scratch is kept");
        handle
            .update(cx, |k, _w, _cx| {
                let kept = PathBuf::from("kept.json");
                assert_eq!(k.browse.open_path.as_ref(), Some(&kept));
                assert!(
                    k.browse.open_tabs.contains(&kept) && !k.browse.open_tabs.contains(&scratch)
                );
            })
            .unwrap();
        std::fs::remove_file(&scratch).ok();
    }

    /// Keyboard navigation end to end (issue #81), through the real bindings + key contexts:
    /// the Browse tree walks and opens with arrows/⏎, ⇧F10 opens the row's menu where →/←
    /// enter and leave the "New ▸" submenu and ⎋ closes it, space ticks a Commit-tree row,
    /// and the branch popup's ⏎ folds a section from its search box.
    #[gpui::test]
    fn keyboard_drives_trees_menus_and_popups(cx: &mut TestAppContext) {
        cx.update(|cx| apply_keymap(cx, &Keymap::default()));
        let (handle, _dir) = boot(cx);
        let press = |cx: &mut TestAppContext, keys: &str| {
            for k in keys.split(' ') {
                cx.update_window(handle.into(), |_, window, cx| {
                    let ks = gpui::Keystroke::parse(k).expect("valid keystroke");
                    window.dispatch_keystroke(ks, cx);
                })
                .unwrap();
                cx.refresh().unwrap(); // a just-opened menu takes focus on its first render
                cx.run_until_parked();
            }
        };

        // Browse tree: root, app.tsx, new.txt.
        handle
            .update(cx, |k, w, cx| k.act_mode_browse(&ModeBrowse, w, cx))
            .unwrap();
        press(cx, "down down enter");
        handle
            .update(cx, |k, _w, _cx| {
                assert_eq!(k.browse.open_path, Some(PathBuf::from("app.tsx")));
            })
            .unwrap();

        // ⇧F10 on the row → its menu, first entry ("New ▸") lit; → steps into the flyout.
        handle
            .update(cx, |k, w, cx| k.act_mode_browse(&ModeBrowse, w, cx))
            .unwrap();
        press(cx, "shift-f10 right");
        handle
            .update(cx, |k, _w, _cx| {
                let m = k.context_menu.as_ref().expect("menu open");
                assert!(matches!(&m.target, MenuTarget::BrowseFile(p, false) if p == &PathBuf::from("app.tsx")));
                assert!(m.submenu == Some(Submenu::New) && m.sub_hl == Some(0));
            })
            .unwrap();
        press(cx, "left escape");
        handle
            .update(cx, |k, w, _cx| {
                assert!(k.context_menu.is_none(), "⎋ after ← closes the menu");
                assert!(
                    k.browse.tree_focus.is_focused(w),
                    "focus returns to the tree"
                );
            })
            .unwrap();

        // Commit tree: cursor onto new.txt, space ticks it out of the commit.
        handle.update(cx, |k, _w, cx| k.enter_commit(cx)).unwrap();
        cx.refresh().unwrap();
        cx.run_until_parked();
        // Entering lands the caret in the message box; ⌘9 again hops to the tree.
        press(cx, "secondary-9");
        let new_txt = PathBuf::from("new.txt");
        let was = handle
            .update(cx, |k, _w, _cx| k.commit.checked.contains(&new_txt))
            .unwrap();
        press(cx, "down space"); // enter_commit selected the first change, app.tsx
        handle
            .update(cx, |k, _w, _cx| {
                assert_eq!(k.files[k.selected.unwrap()].path, new_txt);
                assert_ne!(k.commit.checked.contains(&new_txt), was, "space toggled it");
            })
            .unwrap();

        // Branch popup (focus stays in its search box): ↓↓↓ past New Branch + Pull onto the
        // Local section; ⏎ unfolds it.
        handle.update(cx, super::Kyde::toggle_branch_popup).unwrap();
        cx.run_until_parked();
        press(cx, "down down down enter");
        handle
            .update(cx, |k, _w, _cx| {
                assert_eq!(k.branch.hl, Some(2));
                assert!(k.branch.expanded.contains("sec:local"));
            })
            .unwrap();
    }

    /// The shell exiting (`^D` / `exit`) makes the IO thread emit `CloseRequested`; the Kyde
    /// subscription must close that tab (the "stuck on exited" item). Simulate the event.
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn terminal_child_exit_closes_its_tab(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, _w, cx| {
                k.new_terminal_tab(cx);
                k.new_terminal_tab(cx);
            })
            .unwrap();
        cx.run_until_parked();
        let view = handle
            .update(cx, |k, _w, _cx| k.term.tabs[k.term.panel.active].clone())
            .unwrap();
        view.update(cx, |_v, cx| {
            cx.emit(terminal::TerminalEvent::CloseRequested);
        });
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, _cx| {
                assert_eq!(
                    k.term.tabs.len(),
                    1,
                    "child exit (CloseRequested) closes the tab"
                );
            })
            .unwrap();
    }

    /// Switching view (rail folder/git/history icon, or ⌘ shortcut) while the terminal is
    /// maximized must un-maximize it — otherwise the full-column terminal hides the chosen
    /// view and the click looks like a no-op (the original feedback item).
    #[cfg(feature = "terminal")]
    #[gpui::test]
    fn switching_view_unmaximizes_terminal(cx: &mut TestAppContext) {
        let (handle, _dir) = boot(cx);
        handle
            .update(cx, |k, window, cx| {
                k.act_toggle_terminal(&ToggleTerminal, window, cx);
                k.term.panel.maximized = true;
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(cx, |k, _w, cx| k.switch_mode(Mode::Browse, cx))
            .unwrap();
        handle
            .update(cx, |k, _w, _cx| {
                assert!(
                    !k.term.panel.maximized,
                    "switching view un-maximizes the terminal"
                );
                assert!(k.mode == Mode::Browse);
            })
            .unwrap();
    }
}

/// A full-window dimmed overlay that centers its child. When `dismissable`, clicking the
/// backdrop closes the open overlays; otherwise the backdrop swallows the click (modal).
pub(crate) fn overlay(cx: &mut Context<Kyde>, dismissable: bool) -> gpui::Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        // A dim scrim, not a blackout — the app stays visible behind the modal.
        .bg(gpui::rgba(0x00000099))
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _e, window, cx| {
                if dismissable {
                    this.finder.open = false;
                    this.onboarding.open = false;
                    this.delete_target = None;
                    window.focus(&this.focus_handle);
                    cx.notify();
                }
            }),
        )
}
