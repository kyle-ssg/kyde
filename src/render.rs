//! Rendering for `Kyde` — `impl Render` + every `render_*` method.
//! Split out of `main.rs` (which held ~6k lines); a child module of the crate
//! root, so it reaches the root's (private) `Kyde` fields, helpers, and types
//! directly. Pure view code: builds gpui elements from `Kyde` state.

use super::*;

impl Render for Kyde {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The sidebar's native tab control shows only while a frame draws the sidebar.
        #[cfg(target_os = "macos")]
        platform::segmented::frame_begin();
        let root = self.render_window(window, cx);
        #[cfg(target_os = "macos")]
        platform::segmented::frame_end();
        root
    }
}

impl Kyde {
    /// The main window's whole tree, for [`Render::render`].
    fn render_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        // macOS draws what's its own in this window (sidebar, traffic lights) to match the
        // theme, light or dark.
        #[cfg(target_os = "macos")]
        platform::glass::set_window_dark(window, chrome::theme_dark());
        // Agent alerts sound / bounce for the tab on screen too while Kyde is in the back.
        self.agents.window_active = window.is_window_active();
        let ui = theme::font::ui_family();
        let fs = px(theme::get().ui_font_size);
        // Track the MAIN window's bounds (this `impl Render` runs only for the main window; the
        // modals are `ModalWindow`). The Diff modal opens at these bounds so it's as big as the
        // editor and lands over it.
        self.main_window_bounds = Some(window.window_bounds());
        self.main_window = Some(window.window_handle());
        self.chrome.update(window);

        // Agents-only window: the Agents view is all there is, project or not.
        let only = self.agents_only();
        if only && (self.mode != Mode::Agents || self.diff_view_open) {
            self.mode = Mode::Agents;
            self.diff_view_open = false;
        }

        // No project open → the Projects landing view.
        if self.repo_root.is_none() && !only {
            // Drive the welcome-hero shimmer with a continuous repaint while it's shown.
            if self.recents.paths.is_empty() {
                window.request_animation_frame();
                self.welcome_frame = self.welcome_frame.wrapping_add(1);
            } else if !self.projects_search_focused && !self.onboarding.open {
                // Auto-focus the search box the first time the landing list appears.
                self.projects_search_focused = true;
                let handle = self.project_search.read(cx).focus_handle.clone();
                window.defer(cx, move |window, _cx| window.focus(&handle));
            }
            // The menu button's menu (off macOS) opens over the Projects views too.
            if self.context_menu.is_some() {
                self.focus_menu_if_pending(None, window, cx);
            }
            // No sidebar on the Projects views: no glass under one.
            #[cfg(target_os = "macos")]
            platform::glass::set_side_width(0.0);
            return self.render_projects(ui, fs, cx);
        }
        // A project is open → re-arm the landing auto-focus for next time it's shown.
        self.projects_search_focused = false;

        // An agent tab opened/closed/switched where no `Window` was at hand → focus it now.
        #[cfg(feature = "terminal")]
        if self.agents.focus_pending && self.mode == Mode::Agents && self.agents.cfg.setup_done {
            self.agents.focus_pending = false;
            self.agents_focus_visible(window, cx);
        }

        // A terminal tab closed last frame (^D / × on the focused tab) → focus the new active
        // tab now that it's in the window tree, so typing works without a mouse click.
        #[cfg(feature = "terminal")]
        if self.term.panel.focus_pending {
            self.term.panel.focus_pending = false;
            if self.term.panel.open {
                self.focus_active_terminal(window, cx);
            } else {
                // Last tab closed → panel hid; return focus to the app root so editor/tree
                // shortcuts work without a click.
                window.focus(&self.focus_handle);
            }
        }

        // FPS monitor: drive a continuous repaint so the number reflects the real frame cost
        // (catches drops), and measure the gap between renders.
        if self.fps.show {
            window.request_animation_frame();
            let now = std::time::Instant::now();
            if let Some(last) = self.fps.last {
                let dt = now.duration_since(last).as_secs_f32();
                if dt > 0.0 {
                    let inst = 1.0 / dt;
                    self.fps.value = if self.fps.value <= 0.0 {
                        inst
                    } else {
                        self.fps.value * 0.8 + inst * 0.2
                    };
                }
            }
            self.fps.last = Some(now);
            // The overlay reads `fps.shown`, snapshotted from the live EMA on a ~5/sec throttle
            // so the number is readable rather than blurring every frame.
            let due = self
                .fps
                .shown_at
                .is_none_or(|t| now.duration_since(t).as_secs_f32() >= 0.2);
            if due {
                self.fps.shown = self.fps.value;
                self.fps.shown_at = Some(now);
            }
        }

        // Left activity-rail icon button: folder = Browse, git = Commit (IntelliJ-style).
        let mode_btn = |icon: &'static str,
                        label: &'static str,
                        active: bool,
                        to: Mode,
                        cx: &mut Context<Self>| {
            let t = theme::get();
            // The rail is part of the glass side: its fills are veils there.
            let (on, over) = (chrome::side_selected(cx), chrome::side_hover(cx));
            let glass = chrome::glass_on(cx);
            div()
                .id(icon)
                .size(px(38.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .when(active, |d| d.bg(if glass { on } else { t.bg_light }))
                .when(!active, |d| d.hover(move |d| d.bg(over)))
                .cursor_pointer()
                .tooltip(ui::tip(label))
                // On the system sidebar an icon keeps one colour, as the system's own do: the
                // active one is told by its fill alone.
                .child(svg().path(icon).size(px(22.0)).text_color(if glass {
                    chrome::side_icon(cx)
                } else if active {
                    t.text
                } else {
                    t.line_number
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, _w, cx| this.switch_mode(to, cx)),
                )
        };

        // Native-blended title strip: a draggable frame-colored bar; the macOS traffic
        // lights sit at its left (titlebar is transparent), so we inset past them. Off macOS
        // the strip is a title bar only while the window draws its own decorations (see
        // `chrome`); the menu button sits at its left then, and at its right end under a window
        // manager's title bar (`app_menu_at_right`). On Linux the menus can be a menu bar
        // instead, at the strip's left with the project title beside it (`menu_bar`).
        let client = self.chrome.client.is_some();
        let menu = self.render_app_menu_button(40.0, cx);
        let (menu_left, menu_right) = if self.app_menu_at_right() {
            (None, menu)
        } else {
            (menu, None)
        };
        // Over the glass frame the strip's content starts on the solid side: its glass part
        // holds only the traffic lights, and drags the window.
        let seam = self.glass_seam(only, cx);
        // The native glass under the sidebar is exactly as wide as it.
        #[cfg(target_os = "macos")]
        platform::glass::set_side_width(seam.unwrap_or(0.0));
        let titlebar = div()
            .flex()
            .flex_row()
            .items_center()
            .h(px(40.0))
            .map(|d| match seam {
                Some(x) => {
                    // A fixed basis: `drag_area` is a flex-1 filler, whose zero basis would
                    // otherwise win over the width.
                    // (No gap added: the row's own gap plus the project switcher's padding
                    // already put its badge where the panel's content starts.)
                    let w = px(x.max(chrome::TITLE_INSET));
                    // Over the Agents sidebar its Agents-only toggle sits up here, at the
                    // sidebar's right edge and as low as in an Agents-only window's strip
                    // there — the same spot, so it doesn't jump as it's clicked.
                    let toggle = (!only
                        && self.mode == Mode::Agents
                        && !self.diff_view_open
                        && !self.agents.sidebar_hidden
                        && !self.term_shown().1)
                        .then(|| self.agents_only_toggle(cx));
                    d.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_none()
                            .flex_basis(w)
                            .w(w)
                            .h_full()
                            .child(chrome::drag_area(client, &self.chrome.drag_armed))
                            .when_some(toggle, |d, toggle| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .h_full()
                                        .flex()
                                        .items_center()
                                        .pt(px(theme::FRAME_GAP))
                                        .pr_1p5()
                                        .child(toggle),
                                )
                            }),
                    )
                }
                None => d.pl(px(chrome::TITLE_INSET)),
            })
            .gap_2()
            // Bare on the frame unless the theme gives the strip a colour of its own.
            .when(theme::get().titlebar_bg != theme::get().frame_bg, |d| {
                d.bg(theme::get().titlebar_bg)
            })
            .children(menu_left)
            .children(self.render_menu_bar(cx))
            // What you're working on, right of the traffic lights: project › agent worktree,
            // each a dropdown to switch.
            .when(!only, |d| d.child(self.render_titlebar_project(cx)))
            .child(chrome::drag_area(client, &self.chrome.drag_armed))
            // Git quick-access buttons, right-aligned (issue #92).
            .children(self.render_git_toolbar(cx))
            // ...and the menu button after them where the window manager draws the title bar.
            .when(menu_right.is_some(), |d| d.pr(px(chrome::TITLE_INSET)))
            .children(menu_right)
            .when(client, |d| {
                d.child(chrome::window_controls(
                    self.chrome.maximized,
                    self.chrome.controls,
                ))
            });

        // Left activity rail with the mode icons.
        let rail = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .w(px(RAIL_W))
            // Fixed-width: never let a wide editor (many tabs) shrink the rail via flex.
            .flex_none()
            // Full height — and, over the system sidebar, on down under the status bar's row
            // (stretched by its row rather than sized, so the negative margin lengthens it).
            .map(|d| match self.glass_side_drop(cx) {
                drop if drop > 0.0 => d.mb(px(-drop)),
                _ => d.h_full(),
            })
            // Align the first button with the top of the island (same inset as `body`'s pt),
            // and a matching bottom inset so the bottom-pinned terminal toggle sits symmetric.
            .pt(px(theme::FRAME_GAP))
            .pb(px(theme::FRAME_GAP))
            // On the glass side nothing else tells the rail from the panel beside it (off
            // glass, the panel's island does): a hairline between them.
            .when(chrome::glass_on(cx), |d| {
                d.relative().child(
                    div()
                        .absolute()
                        .top(px(theme::FRAME_GAP))
                        .bottom(px(theme::FRAME_GAP))
                        // On the rail's own edge: midway between its buttons and the panel's
                        // content, which starts a gap inside the panel.
                        .right(px(0.0))
                        .w(px(1.0))
                        .bg(chrome::side_rule(cx)),
                )
            });
        // Agents first — the view Kyde opens into (herdr-style spaces → worktrees → agent
        // tabs). A green badge marks an agent that finished while you were elsewhere.
        #[cfg(feature = "terminal")]
        let rail = {
            let unseen = self.agents_any_unseen();
            let t = theme::get();
            rail.child(
                mode_btn(
                    "icons/bot.svg",
                    "Agents",
                    self.mode == Mode::Agents,
                    Mode::Agents,
                    cx,
                )
                .relative()
                .when(unseen, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(6.0))
                            .right(px(6.0))
                            .size(px(8.0))
                            .rounded_full()
                            .border_1()
                            .border_color(t.frame_bg)
                            .bg(t.status_added),
                    )
                }),
            )
        };
        let rail = rail
            .child(mode_btn(
                "icons/folder.svg",
                "Explorer",
                self.mode == Mode::Browse,
                Mode::Browse,
                cx,
            ))
            .child(mode_btn(
                "icons/git-branch.svg",
                "Commit & Git",
                self.mode == Mode::Commit,
                Mode::Commit,
                cx,
            ))
            .child(mode_btn(
                "icons/history.svg",
                "History",
                self.mode == Mode::History,
                Mode::History,
                cx,
            ));
        // Terminal toggle — pinned to the BOTTOM of the rail (IDE-style tool strip), only
        // when a project is open (the shell roots at the project). A flex spacer between the
        // top nav and this button pushes it down to the bottom edge.
        #[cfg(feature = "terminal")]
        let rail = if self.repo_root.is_some() {
            let t = theme::get();
            let active = self.term.panel.open;
            rail.child(div().flex_1().min_h_0()).child(
                div()
                    .id("rail-terminal")
                    .size(px(38.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .when(active, |d| {
                        d.bg(if chrome::glass_on(cx) {
                            chrome::side_selected(cx)
                        } else {
                            t.bg_light
                        })
                    })
                    .when(!active, |d| {
                        let over = chrome::side_hover(cx);
                        d.hover(move |d| d.bg(over))
                    })
                    .cursor_pointer()
                    .tooltip(ui::tip(format!("Terminal  ({})", pretty_key("ctrl-`"))))
                    .child(svg().path("icons/terminal.svg").size(px(22.0)).text_color(
                        if chrome::glass_on(cx) {
                            chrome::side_icon(cx)
                        } else if active {
                            t.text
                        } else {
                            t.line_number
                        },
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, window, cx| {
                            this.act_toggle_terminal(&ToggleTerminal, window, cx);
                        }),
                    ),
            )
        } else {
            rail
        };

        let inner = if self.diff_view_open {
            self.render_diff_view(ui, fs, window, cx)
        } else {
            match self.mode {
                Mode::Commit => self.render_commit(ui, fs, window, cx),
                Mode::Browse => self.render_browse(ui, fs, window, cx),
                Mode::History => self.render_history(ui, fs, window, cx),
                Mode::Agents => self.render_agents(ui, window, cx),
            }
        };
        // Frame gap around the island panels (rail provides the left chrome).
        let body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0() // contain the editor/tab strip so it scrolls instead of pushing the rail
            // No left pad: the rail's own right margin is the gap to the island (no rail in
            // an Agents-only window → the island needs its own).
            .when(only, |d| d.pl(px(theme::FRAME_GAP)))
            .pr(px(theme::FRAME_GAP))
            .pt(px(theme::FRAME_GAP))
            .pb(px(theme::FRAME_GAP))
            .child(inner);

        // Right column = body (fills) with the terminal panel docked at its bottom. Keeping
        // the panel here (NOT a sibling of the full-height rail) means the rail spans the whole
        // window height, so its bottom-pinned terminal toggle stays put when the panel opens.
        // `relative` so the tab-overflow button (added below) anchors to the body region — it
        // sits BELOW any banners (which are flex-laid-out above main_row), so it tracks them.
        let right_col = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .relative();
        // Maximized terminal hides the body (tree + editor) and fills the whole right column.
        #[cfg(feature = "terminal")]
        let term_max =
            self.term.panel.open && self.repo_root.is_some() && self.term.panel.maximized && !only;
        #[cfg(not(feature = "terminal"))]
        let term_max = false;
        let right_col = right_col.when(!term_max, |c| c.child(body));
        #[cfg(feature = "terminal")]
        let right_col = if self.term.panel.open && self.repo_root.is_some() && !only {
            right_col.child(self.render_terminal_panel(ui, cx))
        } else {
            right_col
        };
        // Tab chooser: floated over the body's top-right so it paints above the tab strip's
        // scroll layer. As a child of `right_col` (laid out below the banners) its `top` is
        // relative to the body, so an update/project-tabs banner can't misalign it.
        let right_col = if self.repo_root.is_some()
            && self.mode == Mode::Browse
            && !self.browse.open_tabs.is_empty()
        {
            right_col.child(self.render_tab_overflow_button(cx))
        } else {
            right_col
        };

        let main_row = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .when(!only, |d| d.child(rail))
            .child(right_col);

        // `root` is reassigned only under the `terminal` feature (the panel's actions); without
        // it the `mut` is unused — allow that precisely, so `RUSTFLAGS=-D warnings` stays green
        // in trim builds.
        #[cfg_attr(not(feature = "terminal"), allow(unused_mut))]
        let mut root = div()
            .key_context("Kyde")
            .track_focus(&self.focus_handle)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(chrome::frame_fill(cx))
            // While dragging any divider, pin its resize cursor (row for vertical, col for
            // horizontal) across the whole window so it doesn't flicker as the pointer sweeps
            // over rows/editor.
            .when_some(self.divider_drag.map(|(k, _)| k.vertical()), |d, vert| {
                if vert {
                    d.cursor_row_resize()
                } else {
                    d.cursor_col_resize()
                }
            })
            .on_action(cx.listener(Self::act_go_to_file))
            .on_action(cx.listener(Self::act_push))
            .on_action(cx.listener(Self::act_pull))
            .on_action(cx.listener(Self::act_find_in_files))
            .on_action(cx.listener(Self::act_actions))
            .on_action(cx.listener(Self::act_new_scratch))
            .on_action(cx.listener(Self::act_delete_file))
            .on_action(cx.listener(Self::act_close_tab))
            .on_action(cx.listener(Self::act_save))
            // The File menu's Save As… / Reveal in Finder act on the open file: listened for
            // only while there is one, so the native menu bar greys them out otherwise.
            .when(self.file_menu_target().is_some(), |d| {
                d.on_action(cx.listener(Self::act_save_as))
                    .on_action(cx.listener(Self::act_reveal_file))
            })
            .on_action(cx.listener(Self::act_commit))
            .on_action(cx.listener(Self::act_mode_commit))
            .on_action(cx.listener(Self::act_mode_browse))
            .on_action(cx.listener(Self::act_sort_lines))
            .on_action(cx.listener(Self::act_sort_keys))
            .on_action(cx.listener(Self::act_reformat))
            .on_action(cx.listener(Self::act_nav_back))
            .on_action(cx.listener(Self::act_nav_forward))
            .on_action(cx.listener(Self::act_copy_files))
            .on_action(cx.listener(Self::act_cut_files))
            .on_action(cx.listener(Self::act_paste_files))
            .on_action(cx.listener(Self::open_keymap))
            .on_action(cx.listener(Self::open_recent_project))
            .on_action(cx.listener(Self::act_open_project))
            .on_action(cx.listener(Self::act_diff_next))
            .on_action(cx.listener(Self::act_diff_prev))
            .on_action(cx.listener(Self::act_toggle_fps))
            .on_action(cx.listener(Self::act_escape))
            .on_action(cx.listener(Self::act_confirm))
            .on_action(cx.listener(Self::act_clear_data))
            .on_action(cx.listener(Self::act_open_plugins))
            .on_action(cx.listener(Self::act_open_changelog))
            .on_action(cx.listener(Self::act_find))
            .on_action(cx.listener(Self::act_replace))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_prev))
            .on_action(cx.listener(Self::close_find))
            .on_action(cx.listener(Self::replace_one))
            .on_action(cx.listener(Self::replace_all))
            .on_action(cx.listener(Self::find_switch_field));
        #[cfg(target_os = "linux")]
        {
            root = self.with_menu_bar_keys(root, cx);
        }
        #[cfg(feature = "terminal")]
        {
            root = root
                .on_action(cx.listener(Self::act_toggle_terminal))
                .on_action(cx.listener(Self::act_new_terminal_tab))
                .on_action(cx.listener(Self::act_close_terminal_tab))
                .on_action(cx.listener(Self::act_agent_toggle_code));
        }
        let root = root
            .on_mouse_move(
                cx.listener(move |this, e: &gpui::MouseMoveEvent, window, cx| {
                    // All dividers share one handler: `drag_divider` tracks the active one 1:1.
                    let sz = window.viewport_size();
                    let (vw, vh) = (f32::from(sz.width), f32::from(sz.height));
                    if this.drag_divider(e.position, vw, vh) {
                        cx.notify();
                    } else if let Some(drag) = this.sb_drag.clone() {
                        // Drag a scrollbar thumb: move the dragged view's content so the thumb
                        // tracks the cursor. Works for any view via the carried scroll handle.
                        let vp = drag.handle.bounds().size;
                        let max = drag.handle.max_offset();
                        let mut o = drag.handle.offset();
                        if drag.horizontal {
                            let (vp_w, max_w) = (f32::from(vp.width), f32::from(max.width));
                            let thumb = (vp_w * vp_w / (vp_w + max_w)).max(28.0);
                            let range = (vp_w - thumb).max(1.0);
                            let d = (f32::from(e.position.x) - drag.start_cursor) * (max_w / range);
                            o.x = px((drag.start_off - d).clamp(-max_w, 0.0));
                        } else {
                            let (vp_h, max_h) = (f32::from(vp.height), f32::from(max.height));
                            let thumb = (vp_h * vp_h / (vp_h + max_h)).max(28.0);
                            let range = (vp_h - thumb).max(1.0);
                            let d = (f32::from(e.position.y) - drag.start_cursor) * (max_h / range);
                            o.y = px((drag.start_off - d).clamp(-max_h, 0.0));
                        }
                        drag.handle.set_offset(o);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| {
                    let was_divider = this.divider_drag.take().is_some();
                    let was_sb = this.sb_drag.take().is_some();
                    if was_divider || was_sb {
                        cx.notify();
                    }
                }),
            )
            // Over the glass frame, everything right of the side panel is one solid surface
            // to the window's edges (first child: it sits under the title bar and panels).
            .children(seam.map(|x| {
                let t = theme::get();
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(x))
                    .right_0()
                    // (No edge line: the system sidebar draws its own.)
                    .bg(t.main_bg)
            }))
            // An Agents-only window's strip is empty: over glass it takes no row of its
            // own (see the drag strip added after the main row).
            .when(!(only && seam.is_some()), |d| d.child(titlebar))
            // Project tabs sit directly under the title bar, above all other UI — but only
            // once more than one project is open. Not over the glass frame: there the title
            // strip's project switcher is the one way to switch, and the side moves up.
            .when(
                self.open_projects.len() > 1 && !only && seam.is_none(),
                |d| d.child(self.render_project_tabs(ui, cx)),
            )
            // Update-available banner sits directly under the titlebar (only when behind).
            .when(self.self_update.available.is_some(), |d| {
                d.child(self.render_update_banner(ui, cx))
            })
            // Merge-in-progress banner — TOP of the window, big and conflict-tinted, so
            // the way back into the conflicts window is always one click away (covers
            // merges started outside kyde too, e.g. a conflicted pull in a terminal).
            .when(self.merge.in_progress.is_some(), |d| {
                d.child(self.render_merge_banner(ui, cx))
            })
            .child(main_row)
            // ...and the glass corner above the sidebar, around the traffic lights, drags the
            // window in its place.
            .when_some(seam.filter(|_| only), |d, x| {
                d.child(
                    chrome::drag_area(client, &self.chrome.drag_armed)
                        .absolute()
                        .top_0()
                        .left_0()
                        .w(px(x))
                        .h(px(40.0)),
                )
            });
        let mut root = root
            // Git-op error + crash banners at the bottom (just above the status bar).
            .when(self.op_error.is_some(), |d| {
                d.child(self.render_op_error_banner(ui, cx))
            })
            // Merge success note ("Merged X into Y") — neutral, ×-dismissed.
            .when(self.merge.note.is_some(), |d| {
                d.child(self.render_merge_note(ui, cx))
            })
            .when(self.pending_crash.is_some(), |d| {
                d.child(self.render_crash_banner(ui, cx))
            })
            // The status bar describes the open project, not the agent worktree on screen —
            // in the Agents view it would mislead, so it's hidden there.
            .when(self.mode != Mode::Agents, |d| {
                d.child(self.render_status_bar(ui, cx))
            });

        if self.branch.popup_open {
            root = root.child(self.render_branch_popup(ui, fs, cx));
        }
        if self.worktree.popup_open {
            root = root.child(self.render_worktree_popup(ui, fs, cx));
        }
        // Rollback / Push / Diff are now separate native windows (`ModalWindow`), not overlays.
        if self.delete_target.is_some() {
            root = root.child(self.render_delete_modal(ui, cx));
        }
        if self.name_prompt.is_some() {
            root = root.child(self.render_name_prompt(ui, cx));
        }
        if self.finder.open {
            // macOS: the finder is a window of its own, on real glass.
            #[cfg(target_os = "macos")]
            let own = self.finder_has_own_window();
            #[cfg(not(target_os = "macos"))]
            let own = false;
            if own {
                #[cfg(target_os = "macos")]
                self.ensure_finder_window(window, cx);
            } else {
                root = root.child(self.render_finder(ui, fs, cx));
            }
        }
        // First visit to the Agents view → its setup overlay (after the keymap picker).
        if self.mode == Mode::Agents && !self.agents.cfg.setup_done && !self.onboarding.open {
            root = root.child(self.render_agents_setup(ui, fs, window, cx));
        }
        if self.onboarding.open {
            root = root.child(self.render_onboarding(ui, fs, cx));
        }
        // Rollback/Push/Local-History menus belong to their own modal windows (rendered
        // in those bodies), not the main window.
        if self
            .context_menu
            .as_ref()
            .is_some_and(|m| m.target.host().is_none())
        {
            self.focus_menu_if_pending(None, window, cx);
            root = root.child(self.render_context_menu(cx));
        }
        if self.fps.show {
            let t = theme::get();
            root = root.child(
                div()
                    .absolute()
                    .top(px(44.0))
                    .right(px(10.0))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(t.panel_bg)
                    .border_1()
                    .border_color(t.divider)
                    .text_color(t.text)
                    .font_family(theme::font::family())
                    .text_size(px(11.0))
                    .child(SharedString::from(format!("{:.0} fps", self.fps.shown))),
            );
        }
        root.children(chrome::resize_handles(self.chrome.client))
            .into_any_element()
    }
}

impl Kyde {
    /// How far the rail and a side panel reach below the main row: over the system sidebar,
    /// under the status bar's row to the window's bottom (the bar itself keeps to the solid
    /// side), so the sidebar isn't cut short by an empty strip. 0 elsewhere.
    pub(crate) fn glass_side_drop(&self, cx: &App) -> f32 {
        if chrome::glass_on(cx) && self.mode != Mode::Agents {
            chrome::STATUS_BAR_H
        } else {
            0.0
        }
    }

    /// The same for a side panel inside the body, which also takes back the body's bottom
    /// gap: it has no island to float there, so its own padding is all that's under it —
    /// the same space as beside it.
    ///
    /// And it runs down beside a docked terminal panel, which keeps to the solid side too.
    pub(crate) fn glass_panel_drop(&self, cx: &App) -> f32 {
        if !chrome::glass_on(cx) {
            return 0.0;
        }
        match self.glass_side_drop(cx) + self.term_docked_h() {
            below if below > 0.0 => below + theme::FRAME_GAP,
            _ => 0.0,
        }
    }

    /// Whether the terminal panel is up in the main window, and whether it fills the column.
    fn term_shown(&self) -> (bool, bool) {
        let shown = cfg!(feature = "terminal")
            && self.term.panel.open
            && self.repo_root.is_some()
            && !self.agents_only();
        (shown, shown && self.term.panel.maximized)
    }

    /// Height the terminal panel takes under the body when docked (0 when it isn't).
    fn term_docked_h(&self) -> f32 {
        // (Without the `terminal` feature there is no panel, and no height to it.)
        #[cfg(feature = "terminal")]
        if let (true, false) = self.term_shown() {
            return self.term.height;
        }
        0.0
    }

    /// Where the window's glass left side ends and its solid content begins (x): the right
    /// edge of the current view's side panel, or of the rail where there's none. `None`
    /// without the glass frame.
    pub(crate) fn glass_seam(&self, only: bool, cx: &App) -> Option<f32> {
        if !chrome::glass_on(cx) {
            return None;
        }
        // The rail's width includes the gap after it; an Agents-only window has no rail.
        let left = if only { theme::FRAME_GAP } else { RAIL_W };
        let panel = match self.mode {
            // No side panel on screen: the full-screen diff, a maximized terminal.
            _ if self.diff_view_open || self.term_shown().1 => None,
            Mode::Agents if !self.agents.sidebar_hidden => Some(self.agents.sidebar_w),
            Mode::Browse | Mode::Commit if !self.browse.tree_collapsed => {
                Some(self.browse.tree_width)
            }
            _ => None,
        };
        Some(panel.map_or(left - theme::FRAME_GAP, |w| left + w))
    }

    /// Width of the editor island = window − rail − body right-pad − (tree + divider, or the
    /// collapsed strip + gap). Used to size the browse editor and the markdown split.
    pub(crate) fn editor_island_w(&self, window: &Window) -> f32 {
        let win_w = f32::from(window.viewport_size().width);
        let left_chrome = if self.browse.tree_collapsed {
            RAIL_W + theme::FRAME_GAP + ui::COLLAPSED_STRIP_W + theme::FRAME_GAP
        } else {
            RAIL_W + theme::FRAME_GAP + self.browse.tree_width + theme::FRAME_GAP
        };
        (win_w - left_chrome).max(100.0)
    }

    /// Wrap any scrollable `content` pane with always-visible scrollbars in **reserved gutters**
    /// (a thin column on the right for vertical, a thin row at the bottom for horizontal), each
    /// shown only when that axis overflows. Reusable across views (browse editor, file tree, …):
    /// the caller passes the pane's `ScrollHandle`, the total width available to the pane, and a
    /// `SbView` tag (which reframe-dims slot to debounce against).
    ///
    /// The pane is sized to an EXPLICIT width (`avail_w − v-bar`) rather than `flex_1`: a
    /// `flex_1` pane holding content-wide children refuses to shrink below that content (gpui
    /// doesn't reset min-content through `overflow_scroll`), so it would eat the whole area and
    /// push the right gutter off-screen.
    ///
    /// Thumbs are draggable: `on_mouse_down` arms `sb_drag` with this view's handle, the root
    /// `on_mouse_move` scrolls it.
    pub(crate) fn with_scrollbars(
        &mut self,
        content: gpui::Stateful<gpui::Div>,
        scroll: ScrollHandle,
        avail_w: f32,
        view: SbView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme::get();
        let max = scroll.max_offset();
        let vp = scroll.bounds().size;
        let off = scroll.offset();
        const BAR: f32 = 12.0; // gutter thickness
        let has_v = max.height > px(1.0);
        let has_h = max.width > px(1.0);
        // Explicit pane width so the v-gutter fits beside it instead of being pushed off-edge.
        let pane_w = (avail_w - if has_v { BAR } else { 0.0 }).max(50.0);
        // `min_h_0` so the scroll pane takes the flex viewport height, not its (taller) content
        // height — otherwise its measured bounds are wrong and the content can over-scroll.
        let pane = content
            .w(px(pane_w))
            .min_w_0()
            .min_h_0()
            .flex_none()
            .h_full();
        // Scroll metrics are only valid after the pane has painted, so the first frame after
        // open/resize reads stale (often zero) dims and the bars don't show. Track the inputs
        // that change the bars — pane width AND the painted viewport/overflow — and request one
        // more frame when any differ from what we drew with. Settles the frame after layout
        // stabilises, so it does not loop.
        let dims = (px(pane_w), vp.width, vp.height, max.width, max.height);
        if self.scroll_dims.get(&view) != Some(&dims) {
            self.scroll_dims.insert(view, dims);
            let entity = cx.entity();
            window.on_next_frame(move |_, cx| entity.update(cx, |_, cx| cx.notify()));
        }
        // Use the known `pane_w` (not the post-paint `vp.width`, which lags a frame) for the
        // horizontal track; `vp.height` is stable since the pane is always full height.
        let vp_h = f32::from(vp.height);
        // Track lengths shrink to leave room for the perpendicular bar's corner.
        let v_track = vp_h - if has_h { BAR } else { 0.0 };
        let h_track = pane_w - if has_v { BAR } else { 0.0 };

        // A thumb: `horizontal` picks the axis; positioned with a small offset inside its own
        // BAR-thick gutter (the gutter itself is edge-placed by flex). Captures `scroll` so the
        // drag it arms targets this view.
        let scroll_ref = &scroll;
        let thumb = |horizontal: bool, len: f32, pos: f32| {
            let sc = scroll_ref.clone();
            let base = div()
                .absolute()
                .rounded_full()
                .bg(t.line_number)
                .opacity(0.5)
                .hover(|s| s.opacity(0.85))
                .cursor_pointer();
            // Thinner than the gutter and centred in it, so there's an even margin on both
            // sides of the thumb (BAR − THUMB split in half) instead of it hugging one edge.
            const THUMB: f32 = 6.0;
            let m = (BAR - THUMB) / 2.0;
            let positioned = if horizontal {
                base.id("sb-h")
                    .top(px(m))
                    .left(px(pos))
                    .h(px(THUMB))
                    .w(px(len))
            } else {
                base.id("sb-v")
                    .left(px(m))
                    .top(px(pos))
                    .w(px(THUMB))
                    .h(px(len))
            };
            positioned
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &gpui::MouseDownEvent, _w, cx| {
                        cx.stop_propagation();
                        let cursor = if horizontal {
                            f32::from(e.position.x)
                        } else {
                            f32::from(e.position.y)
                        };
                        let start_off = if horizontal {
                            f32::from(sc.offset().x)
                        } else {
                            f32::from(sc.offset().y)
                        };
                        this.sb_drag = Some(crate::SbDrag {
                            handle: sc.clone(),
                            horizontal,
                            start_cursor: cursor,
                            start_off,
                        });
                        cx.notify();
                    }),
                )
                .into_any_element()
        };

        // Inset the thumb travel by `END` at both ends of the track so it can't run all the way
        // into the rounded-island corners / top controls — it stops short top and bottom.
        const END: f32 = 8.0;
        let v_gutter = has_v.then(|| {
            let (thumb_h, top) =
                scrollbar_thumb(v_track, f32::from(max.height), f32::from(off.y), END);
            div()
                .w(px(BAR))
                .flex_none()
                .h_full()
                .relative()
                .child(thumb(false, thumb_h, top))
        });
        let h_gutter = has_h.then(|| {
            let (thumb_w, left) =
                scrollbar_thumb(h_track, f32::from(max.width), f32::from(off.x), END);
            div()
                .h(px(BAR))
                .flex_none()
                .w_full()
                .relative()
                .child(thumb(true, thumb_w, left))
        });

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .child(pane)
                    .children(v_gutter),
            )
            .children(h_gutter)
            .into_any_element()
    }
}
