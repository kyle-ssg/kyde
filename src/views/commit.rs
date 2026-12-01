//! Commit (git staging) view — changed-files tree, per-hunk staging, commit message box.
//! Crate-root child module.

use crate::*;

/// Largest working file the Commit view reads and diffs. Past this it's a log or a dump,
/// and reading + diffing it on the UI thread would stall (or, at GBs, exhaust) the app.
const DIFF_MAX_BYTES: u64 = 20 << 20;

impl Kyde {
    pub(crate) fn render_commit(
        &mut self,
        ui: &'static str,
        fs: gpui::Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        // A plain (non-git) folder has no git actions at all — say so clearly and offer to
        // initialise a repository, rather than showing an empty "nothing to commit" screen
        // that looks broken (issue #66).
        if !self.is_git {
            return self.render_no_git(ui, cx);
        }
        let commit_n = self.files.len();
        let push_n = self.sync.push_files.len();
        // Nothing to commit AND nothing to push → a single centered message.
        if commit_n == 0 && push_n == 0 {
            return ui::empty_state("You have nothing to commit or push", ui).into_any_element();
        }

        // Only tabs with content are shown; fall back to the available one if the selected
        // tab is the empty one (state is normalised after commit/push, this is a display guard).
        let active = match self.git_tab {
            GitTab::Commit if commit_n == 0 => GitTab::Push,
            GitTab::Push if push_n == 0 => GitTab::Commit,
            other => other,
        };
        // Tab bar (Commit / Push), then the active tab's left column + shared diff pane.
        let tabs = self.render_git_tabs(active, cx);
        // The Commit tab's files panel can be minimised to a thin strip (the `−` button in its
        // header), handing the full width to the side-by-side diff.
        let collapsed = active == GitTab::Commit && self.commit.collapsed;
        // Auto-focus the commit-message box when the Commit view opens (deferred so the input
        // element is in the tree first). Only when its tab is active and not collapsed — the
        // box isn't rendered otherwise.
        if self.commit.focus_msg && active == GitTab::Commit && !collapsed {
            self.commit.focus_msg = false;
            let handle = self.commit.editor.read(cx).focus_handle.clone();
            window.focus(&handle);
            window.defer(cx, move |window, _cx| window.focus(&handle));
        }
        let divider = div()
            .id("commit-divider")
            .w(px(theme::FRAME_GAP))
            .h_full()
            .flex_none()
            .cursor_col_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &gpui::MouseDownEvent, window, cx| {
                    this.start_divider_drag(Divider::Tree, e.position, window);
                    cx.notify();
                }),
            );
        // `min_w_0` is essential: without it the diff island (flex_1) sizes to its wide editor
        // content instead of the remaining row width, and the last flex child (the right diff
        // pane) collapses to zero — the side-by-side then shows only the base. History's diff
        // works because its container already sets `min_w_0`.
        let mut body = div().flex().flex_row().flex_1().min_h_0().min_w_0();
        if collapsed {
            // Thin strip with a `»` expand button where the files panel was (same affordance as
            // the Browse tree's collapsed strip). No resize divider — nothing to resize.
            body = body.child(
                ui::collapsed_strip().child(
                    ui::icon_btn("commit-expand", 24.0)
                        .text_size(px(15.0))
                        .tooltip(ui::tip("Expand files panel"))
                        .child("»")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, _w, cx| {
                                this.commit.collapsed = false;
                                cx.notify();
                            }),
                        ),
                ),
            );
        } else {
            let left = match active {
                GitTab::Commit => self.render_commit_left(ui, cx),
                GitTab::Push => self.render_push_left(ui, cx),
            };
            body = body.child(left).child(divider);
        }
        let body = body.child(self.render_diff_with_find(ui, fs, window, cx));

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(tabs)
            .child(body)
            .into_any_element()
    }

    /// Tab strip atop the git view: Commit (working changes) and Push (committed-but-unpushed),
    /// each with a count badge when non-empty.
    fn render_git_tabs(&self, active: GitTab, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme::get();
        let ui = theme::font::ui_family();
        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .flex_none()
            .px_1()
            .pb(px(theme::FRAME_GAP))
            .font_family(ui)
            .text_size(px(t.ui_font_size));
        // A tab is shown only when it has files (reusable pill component, IntelliJ-style).
        if !self.files.is_empty() {
            row = row.child(
                tab_pill(
                    "git-tab-commit",
                    "Commit",
                    self.files.len(),
                    active == GitTab::Commit,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _e, _w, cx| this.set_git_tab(GitTab::Commit, cx)),
                ),
            );
        }
        if !self.sync.push_files.is_empty() {
            row = row.child(
                tab_pill(
                    "git-tab-push",
                    "Push",
                    self.sync.push_files.len(),
                    active == GitTab::Push,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _e, _w, cx| this.set_git_tab(GitTab::Push, cx)),
                ),
            );
        }
        row.into_any_element()
    }

    /// The Commit tab's visible tree rows: the root + its expanded descendants, narrowed by
    /// the search box (keeping the root, matching files, and folders holding a match).
    pub(crate) fn commit_visible_rows(&self, cx: &App) -> Vec<tree::Row> {
        let mut visible = self.commit.tree.visible_with_root(&self.commit.expanded);
        tree::retain_matching(
            &mut visible,
            self.files.iter().map(|f| f.path.as_path()),
            self.commit.search.read(cx).text(),
        );
        visible
    }

    /// Left column of the Commit tab: the changed-files tree (search + checkboxes) + the
    /// commit-message bar.
    fn render_commit_left(&self, ui: &'static str, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme::get();
        let root_name = self.project_name();
        let visible = self.commit_visible_rows(cx);
        // Per-frame lookups computed once (not per row × every changed file).
        let file_ix = file_index(&self.files);
        let folder_checked = folders_all_checked(&self.files, &self.commit.checked);
        let rows: Vec<gpui::AnyElement> = visible
            .into_iter()
            .map(|r| {
                let is_root = r.path.as_os_str().is_empty();
                let checked = if r.is_dir {
                    folder_checked.get(&r.path).copied().unwrap_or(false)
                } else {
                    self.commit.checked.contains(&r.path)
                };
                let file_idx = (!r.is_dir)
                    .then(|| file_ix.get(r.path.as_path()).copied())
                    .flatten();
                // The keyboard cursor: a folder when it's on one, else the selected file.
                let selected = match &self.commit.dir_cursor {
                    Some(dir) => *dir == r.path,
                    None => file_idx.is_some() && self.selected == file_idx,
                };
                let name_color = file_idx
                    .and_then(|i| self.files.get(i))
                    .map_or(t.text, |f| status_color(f.status));
                let name: SharedString = if is_root {
                    root_name.clone().into()
                } else {
                    r.path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default()
                        .into()
                };
                let expanded = self.commit.expanded.contains(&r.path);
                let is_dir = r.is_dir;
                // The whole change set's `+a −r` total on the root row only — per-file counts
                // live in the diff's floating pill, so filenames keep the full row width.
                let stats = is_root
                    .then(|| {
                        let (a, d) = self
                            .stats
                            .values()
                            .fold((0, 0), |(a, d), (fa, fd)| (a + fa, d + fd));
                        ui::line_stats(a, d)
                    })
                    .flatten();
                let (p_act, p_check, p_ctx) = (r.path.clone(), r.path.clone(), r.path.clone());
                ui::tree::item(
                    cx,
                    self.dragging(Divider::Tree),
                    &r.path,
                    is_dir,
                    expanded,
                    r.depth,
                    selected,
                    name,
                    name_color,
                    Some(checked),
                    stats,
                    false,
                    None,
                    None,
                    move |this, _e, window, cx| {
                        window.focus(&this.commit.tree_focus);
                        if is_dir {
                            this.toggle_commit_dir(p_act.clone(), cx);
                        }
                        this.commit_cursor_to(p_act.clone(), cx);
                        cx.notify();
                    },
                    move |this, cx| this.toggle_commit_check(p_check.clone(), is_dir, cx),
                    move |this, pos, cx| {
                        this.open_menu(pos, MenuTarget::CommitPath(p_ctx.clone(), is_dir), cx);
                    },
                )
            })
            .collect();
        // File-list island (same island styling/width as the Browse tree): a fixed search
        // header (filter box + divider) over the scrollable changed-files list.
        // Header: filter box + a `−` button that minimises the panel to a thin strip (same
        // affordance as the Browse tree), handing the full width to the side-by-side diff.
        let collapse_btn = ui::icon_btn("commit-minimize", 22.0)
            .text_size(px(16.0))
            .tooltip(ui::tip("Collapse files panel"))
            .child("−")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| {
                    this.commit.collapsed = true;
                    cx.notify();
                }),
            );
        // ↑↓ / ⏎ from the filter box walk the filtered tree (issue #81).
        let search_header = nav_keys(
            div().key_context(ui::nav::NAV_LIST),
            NavTarget::CommitTree,
            cx,
        )
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .px_2()
        .py_1p5()
        .text_size(px(theme::get().ui_font_size))
        .child(div().flex_1().min_w_0().child(self.commit.search.clone()))
        .child(collapse_btn);
        let search_hr = ui::hr();
        let file_list = nav_keys(
            div()
                .id("commit-tree")
                .track_focus(&self.commit.tree_focus)
                .key_context("NavList NavTree"),
            NavTarget::CommitTree,
            cx,
        )
        .overflow_y_scroll()
        .track_scroll(&self.commit.tree_scroll)
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .px_1()
        .py_1()
        .children(rows);
        let list_island = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .bg(chrome::side_fill(cx))
            .rounded(px(theme::ISLAND_RADIUS))
            .text_color(chrome::side_text(cx))
            .font_family(ui)
            .text_size(px(theme::get().ui_font_size + 1.0))
            .child(search_header)
            .child(search_hr)
            .child(file_list);

        // Left column: file list + commit message, the same width as the Browse tree.
        div()
            .flex()
            .flex_col()
            .gap(px(theme::FRAME_GAP))
            .w(px(self.browse.tree_width))
            .flex_none()
            // Over the system sidebar it runs under the status bar's row to the window's
            // bottom (stretched by its row, so the negative margin lengthens it).
            .map(|d| match self.glass_panel_drop(cx) {
                drop if drop > 0.0 => d.mb(px(-drop)),
                _ => d.h_full(),
            })
            .child(list_island)
            .child(self.render_commit_bar(cx))
            .into_any_element()
    }

    fn render_commit_bar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme::get();
        // Cancel → back to the Browse (code) view.
        let cancel_btn = btn_secondary("commit-cancel", "Cancel")
            .py_2()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| {
                    this.mode = Mode::Browse;
                    cx.notify();
                }),
            );
        // Emphasized primary CTA: standard primary button + taller pad + semibold. While a
        // commit is in flight it's dimmed + labelled "Committing…" (clicks are no-ops).
        let committing = self.commit.committing;
        let commit_btn = btn_primary_state(
            "commit",
            if committing {
                "Committing…"
            } else {
                "Commit"
            },
            committing,
        )
        .py_2()
        .font_weight(FontWeight::SEMIBOLD)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _e, _w, cx| {
                this.commit_now(cx);
                cx.notify();
            }),
        );

        div()
            .flex()
            .flex_col()
            .gap_2()
            .h(px(150.0))
            .flex_none()
            .p_2()
            .bg(chrome::side_fill(cx))
            .rounded(px(theme::ISLAND_RADIUS))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .bg(t.bg_mid)
                    .rounded_md()
                    // A message longer than the box scrolls inside it.
                    .child(
                        div()
                            .id("commit-msg-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.commit.msg_scroll)
                            .child(self.commit.editor.clone()),
                    ),
            )
            // Cancel + Commit on their own line, right-aligned.
            .child(ui::modal_footer().child(cancel_btn).child(commit_btn))
            .into_any_element()
    }

    pub(crate) fn select(&mut self, idx: usize) {
        self.select_with(idx, None);
    }

    /// Select a changed file and load it into the diff editors. `cx` is needed to push
    /// content into the editor entities; when called without a context (e.g. during a
    /// plain `refresh`) the editors are left as-is and only `diff.current` updates.
    pub(crate) fn select_with(&mut self, idx: usize, cx: Option<&mut Context<Self>>) {
        self.selected = Some(idx);
        self.commit.focus.clear(); // a single selection drops any folder-group highlight
        self.commit.dir_cursor = None; // …and the tree's cursor lands on the file
        let Some(file) = self.files.get(idx).cloned() else {
            return;
        };
        // Image files preview as an image (like Browse), not a text diff. Clear it for every
        // other selection so a stale preview never lingers.
        self.diff.image = None;
        if is_image(&file.path) {
            self.diff.current = None;
            self.diff.path = None; // keep autosave disabled — never write an image pane
            self.diff.image = Some(file.path.clone()); // set unconditionally — refresh re-selects with cx=None
            if let Some(cx) = cx {
                // Drop any stale text so nothing flashes behind the image.
                self.diff.left.update(cx, |e, cx| {
                    e.set_content(String::new(), Lang::PlainText, cx);
                });
                self.diff.right.update(cx, |e, cx| {
                    e.set_content(String::new(), Lang::PlainText, cx);
                });
            }
            return;
        }
        if let Some(repo) = self.repo() {
            // A deleted file has no working copy: its "after" is empty, so the diff shows the
            // old content on the left only (render_diff drops the empty right pane). Reading
            // the (now-absent) file would otherwise error into the binary path below.
            let after = if matches!(file.status, FileStatus::Deleted) {
                String::new()
            } else {
                // A binary / unreadable working file errors here — don't feed an empty
                // string through the diff (it would render as "all deleted" and, worse,
                // the right pane's autosave would truncate the file to empty). A huge one
                // (a stray log or dump) isn't read at all.
                let size = std::fs::metadata(repo.root().join(&file.path)).map_or(0, |m| m.len());
                let read = (size <= DIFF_MAX_BYTES)
                    .then(|| repo.working_content(&file.path).ok())
                    .flatten();
                let Some(a) = read else {
                    self.diff.current = None;
                    if let Some(cx) = cx {
                        self.diff.path = None; // disables diff_autosave for this file
                        let msg = if size > DIFF_MAX_BYTES {
                            format!("File too large to diff ({} MB).", size / 1_000_000)
                        } else {
                            String::from("Binary or non-text file — no diff.")
                        };
                        self.diff
                            .left
                            .update(cx, |e, cx| e.set_content(msg.clone(), Lang::PlainText, cx));
                        self.diff
                            .right
                            .update(cx, |e, cx| e.set_content(msg, Lang::PlainText, cx));
                    }
                    return;
                };
                a
            };
            let before = repo.base_content(&file.path).unwrap_or_default();
            let lang = self.effective_lang(&file.path);
            match cx {
                // No context (e.g. during a plain `refresh`): update only the diff model,
                // leaving the editor entities as-is.
                None => {
                    self.diff.current = Some(FileDiff::compute(&before, &after));
                }
                // With a context, load both panes (editable working diff: right unlocked).
                Some(cx) => {
                    self.load_diff_panes(file.path.clone(), before, after, lang, false, cx);
                }
            }
        }
    }

    /// Indices into `self.files` that are committable/rollback-able under `path`:
    /// a file → itself; a folder → every change beneath it; the repo root (`""`) → all.
    pub(crate) fn changed_under(&self, path: &std::path::Path) -> Vec<usize> {
        self.files
            .iter()
            .enumerate()
            .filter(|(_, f)| f.path == path || f.path.starts_with(path))
            .map(|(i, _)| i)
            .collect()
    }

    /// True if there is anything to commit/rollback under `path` — gates the Browse
    /// context menu so Commit/Rollback never show on unchanged files or folders.
    pub(crate) fn has_changes_under(&self, path: &std::path::Path) -> bool {
        !self.changed_under(path).is_empty()
    }

    /// Rebuild the commit view's folder tree from the current changed files. `check_all`
    /// re-checks everything (entering the view); otherwise existing checks are preserved
    /// (dropping files that are no longer changed).
    pub(crate) fn rebuild_commit_view(&mut self, check_all: bool) {
        let paths: Vec<PathBuf> = self.files.iter().map(|f| f.path.clone()).collect();
        self.commit.tree = tree::Tree::build(&paths);
        // Expand the whole tree (root + every ancestor dir) so all changes are visible.
        self.commit.expanded.clear();
        self.commit.expanded.insert(PathBuf::new());
        for p in &paths {
            for anc in p.ancestors().skip(1) {
                self.commit.expanded.insert(anc.to_path_buf());
            }
        }
        let live: std::collections::HashSet<PathBuf> = paths.into_iter().collect();
        if check_all {
            self.commit.checked = live.clone();
        } else {
            self.commit.checked.retain(|p| live.contains(p));
        }
        self.commit.excluded_hunks.retain(|p, _| live.contains(p));
    }

    /// Whether every changed file under `path` (a folder, or `""` = root) is checked.
    pub(crate) fn folder_all_checked(&self, path: &std::path::Path) -> bool {
        let desc = self.changed_under(path);
        !desc.is_empty()
            && desc.iter().all(|&i| {
                self.files
                    .get(i)
                    .is_some_and(|f| self.commit.checked.contains(&f.path))
            })
    }

    /// Toggle a commit checkbox. For a folder, set every changed file under it to match
    /// (uncheck-all if currently all checked, else check-all).
    pub(crate) fn toggle_commit_check(
        &mut self,
        path: PathBuf,
        is_dir: bool,
        cx: &mut Context<Self>,
    ) {
        if is_dir {
            let want = !self.folder_all_checked(&path);
            let descendants: Vec<PathBuf> = self
                .changed_under(&path)
                .iter()
                .filter_map(|&i| self.files.get(i))
                .map(|f| f.path.clone())
                .collect();
            for p in descendants {
                if want {
                    self.commit.checked.insert(p);
                } else {
                    self.commit.checked.remove(&p);
                }
            }
        } else if !self.commit.checked.remove(&path) {
            self.commit.checked.insert(path);
        }
        cx.notify();
    }

    /// Tick/untick a hunk's include-in-commit checkbox (diff gutter). Unticked hunks are
    /// kept out of the commit: `commit_now` stages the file's content with them reverted
    /// to base, leaving the working tree untouched.
    pub(crate) fn toggle_hunk_included(&mut self, hi: usize, cx: &mut Context<Self>) {
        let Some(path) = self.diff.path.clone() else {
            return;
        };
        let set = self.commit.excluded_hunks.entry(path).or_default();
        if !set.remove(&hi) {
            set.insert(hi);
        }
        cx.notify();
    }

    pub(crate) fn toggle_commit_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if !self.commit.expanded.remove(&dir) {
            self.commit.expanded.insert(dir);
        }
        cx.notify();
    }

    /// Browse → "Commit": jump to the Commit view with every change under the target
    /// (a file or a whole folder) highlighted as a group, the first one open for diff.
    pub(crate) fn menu_commit_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let idxs = self.changed_under(&path);
        self.context_menu = None;
        let Some(&first) = idxs.first() else {
            cx.notify();
            return;
        };
        self.mode = Mode::Commit;
        // Build the commit tree (we may be arriving straight from Browse, never having entered
        // the commit view) without clobbering it; we set the checkboxes explicitly below.
        self.rebuild_commit_view(false);
        // `select_with(.., Some(cx))` (not `select`) so the first file's diff actually opens —
        // plain `select` passes cx=None and leaves the pane on "Select a file". Clears
        // commit_focus, so the group is set afterwards.
        self.select_with(first, Some(cx));
        let group: std::collections::HashSet<PathBuf> = idxs
            .iter()
            .filter_map(|&i| self.files.get(i))
            .map(|f| f.path.clone())
            .collect();
        self.commit.focus = group.clone();
        // Tick exactly the right-clicked path's changes — "Commit this folder/file" means those
        // files are the ones staged for the commit (otherwise the view opens with nothing
        // checked and the Commit button does nothing).
        self.commit.checked = group;
        cx.notify();
    }

    /// After a revert leaves the working tree clean, drop back to the file (Browse) view —
    /// there's nothing left to commit, so the git view would just be empty.
    pub(crate) fn exit_commit_if_clean(&mut self) {
        if self.mode == Mode::Commit && self.files.is_empty() {
            self.mode = Mode::Browse;
        }
    }

    pub(crate) fn commit_now(&mut self, cx: &mut Context<Self>) {
        if self.commit.committing {
            return;
        }
        let msg = self.commit.editor.read(cx).text().trim().to_string();
        if msg.is_empty() || self.commit.checked.is_empty() {
            return;
        }
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        // Snapshot what to stage vs unstage so the actual git work runs off the UI thread
        // (staging + commit shell out per file — keep the button responsive + show feedback).
        let checked: Vec<PathBuf> = self.commit.checked.iter().cloned().collect();
        // An unticked untracked file has nothing staged — skip it rather than shell out an
        // unstage per file (a fresh scaffold can leave hundreds unticked).
        let all: Vec<PathBuf> = self
            .files
            .iter()
            .filter(|f| f.status != FileStatus::Untracked || self.commit.checked.contains(&f.path))
            .map(|f| f.path.clone())
            .collect();
        let excluded = self.commit.excluded_hunks.clone();
        // For the local-history "Commit: <subject>" stamp on success.
        let committed = checked.clone();
        let subject = msg.lines().next().unwrap_or_default().to_string();
        self.commit.committing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let repo = Repo::discover(&root)?;
                    for p in &all {
                        if !checked.contains(p) {
                            repo.unstage(p)?;
                            continue;
                        }
                        match excluded.get(p).filter(|s| !s.is_empty()) {
                            None => repo.stage(p)?,
                            Some(excl) => stage_partial(&repo, p, excl)?,
                        }
                    }
                    repo.commit(&msg)
                })
                .await;
            this.update(cx, |this, cx| {
                this.commit.committing = false;
                match result {
                    Ok(()) => {
                        this.commit.editor.update(cx, |e, cx| {
                            e.set_content(String::new(), Lang::PlainText, cx);
                        });
                        // Committed hunks are gone and the survivors renumber — reset to
                        // fully-included rather than let stale unticks land on new hunks.
                        this.commit.excluded_hunks.clear();
                        // Local history: stamp the committed state on each file's timeline
                        // (WebStorm's "Commit changes: …" marker).
                        this.lh_snapshot_now(committed, &format!("Commit: {subject}"), cx);
                        this.refresh(cx);
                        // Tab may be empty now → flip to Push if it has work.
                        this.normalize_git_tab(cx);
                    }
                    Err(e) => this.fail("Commit", e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn act_commit(&mut self, _: &DoCommit, _: &mut Window, cx: &mut Context<Self>) {
        // ⌘K opens the git view with the current file selected (the actual commit happens
        // from the Commit button), IntelliJ-style.
        self.enter_commit(cx);
    }

    /// ⌘9 / ⌃⇧G — the Commit view (caret in the message box). Pressed again while there,
    /// it hops the keyboard between the message box and the changed-files list.
    pub(crate) fn act_mode_commit(
        &mut self,
        _: &ModeCommit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mode != Mode::Commit || self.diff_view_open {
            self.switch_mode(Mode::Commit, cx);
            return;
        }
        let msg = self.commit.editor.read(cx).focus_handle.clone();
        let list = match self.git_tab {
            GitTab::Commit => self.commit.tree_focus.clone(),
            GitTab::Push => self.commit.push_focus.clone(),
        };
        if msg.is_focused(window) || self.git_tab == GitTab::Push {
            window.focus(&list);
        } else {
            window.focus(&msg);
        }
    }

    /// Switch to Commit mode: re-read git status (so edits made in Browse show up) and
    /// load the selected file into the diff editors.
    pub(crate) fn enter_commit(&mut self, cx: &mut Context<Self>) {
        self.mode = Mode::Commit;
        self.diff_view_open = false;
        // Drop the caret into the commit-message box on the next frame (render_commit consumes
        // this once the input element is in the tree).
        self.commit.focus_msg = true;
        if let Some(repo) = self.repo() {
            // Re-read so a Browse edit from a moment ago is listed. Not when the last read
            // hit the untracked cap: then git walks a huge folder for seconds, so keep the
            // list the background refresh read and refresh it off the UI thread instead.
            if self.untracked_capped {
                self.refresh(cx);
            } else {
                self.files = repo.status().unwrap_or_default();
            }
            // One push-base resolution feeds both (`push_files()` would resolve it again).
            let base = repo.push_base();
            self.sync
                .set_push_files(repo.diff_files(&base, Some("HEAD"), &[]));
            self.sync.push_base = base;
        }
        // Default to the tab that has work: Push if there's nothing to commit but commits
        // are waiting to be pushed; Commit otherwise.
        self.git_tab = if self.files.is_empty() && !self.sync.push_files.is_empty() {
            GitTab::Push
        } else {
            GitTab::Commit
        };
        // On the Push tab, select the first push file so its diff shows immediately.
        if self.git_tab == GitTab::Push {
            self.rebuild_commit_view(true);
            self.select_push_file(0, cx);
            cx.notify();
            return;
        }
        self.rebuild_commit_view(true);
        // Prefer the currently-open file, else the prior selection, else the first change.
        let idx = self
            .browse
            .open_path
            .as_ref()
            .and_then(|p| self.files.iter().position(|f| &f.path == p))
            .or(match self.selected {
                Some(i) if i < self.files.len() => Some(i),
                _ => None,
            })
            .or(if self.files.is_empty() { None } else { Some(0) });
        if let Some(i) = idx {
            self.select_with(i, Some(cx));
        } else {
            self.selected = None;
            self.diff.path = None;
            self.diff.left.update(cx, |e, cx| {
                e.set_content(String::new(), Lang::PlainText, cx);
            });
            self.diff.right.update(cx, |e, cx| {
                e.set_content(String::new(), Lang::PlainText, cx);
            });
        }
        cx.notify();
    }

    /// The Commit/Git view for a plain folder that is NOT a git repository (issue #66):
    /// state plainly why there are no git actions, and offer to `git init` here.
    pub(crate) fn render_no_git(
        &self,
        ui: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme::get();
        let init_btn = btn_primary("git-init", "Initialize Git Repository").on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _e, _w, cx| this.request_git_init(cx)),
        );
        div()
            .flex()
            .flex_1()
            .h_full()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .bg(t.main_bg)
            .rounded(px(theme::ISLAND_RADIUS))
            .font_family(ui)
            .child(
                svg()
                    .path("icons/git-branch.svg")
                    .size(px(40.0))
                    .text_color(t.line_number),
            )
            .child(
                div()
                    .text_size(px(theme::get().ui_font_size + 3.0))
                    .text_color(t.text)
                    .child("Not a git repository"),
            )
            .child(
                div()
                    .max_w(px(360.0))
                    .text_center()
                    .text_size(px(theme::get().ui_font_size))
                    .text_color(t.secondary_text)
                    .child(
                        "This folder isn’t tracked by git, so there’s nothing to commit, \
                         push, or browse in history. Initialize a repository to start \
                         versioning it.",
                    ),
            )
            .child(init_btn)
            .into_any_element()
    }

    /// "Initialize Git Repository": `git init` straight away, unless the folder is the
    /// home folder (or holds it) or has more files than the Browse walk lists. Git would
    /// list every file in there as an untracked change, so ask first (#137).
    pub(crate) fn request_git_init(&mut self, cx: &mut Context<Self>) {
        self.commit.init_warning = self.git_init_warning();
        if self.commit.init_warning.is_some() {
            self.open_modal_window(
                ModalKind::ConfirmGitInit,
                "Initialize Git Repository",
                460.0,
                220.0,
                cx,
            );
        } else {
            self.do_git_init(cx);
        }
    }

    /// Why `git init` in the open folder needs a second look, as the confirmation's
    /// (title, text), or `None`.
    fn git_init_warning(&self) -> Option<(&'static str, &'static str)> {
        let root = self.repo_root.as_ref()?;
        let canon = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
        let home = std::env::var_os("HOME").map(PathBuf::from);
        if home.is_some_and(|h| canon(&h).starts_with(canon(root))) {
            return Some((
                "Initialize a repository in your home folder?",
                "Git would list every file in your home folder as an untracked change. \
                 You usually want a project folder instead.",
            ));
        }
        (self.browse.all_files.len() >= DIR_WALK_CAP).then_some((
            "Initialize a repository here?",
            "This folder holds a very large number of files, and git would list each one \
             as an untracked change. Add a .gitignore for build output and caches first, \
             or pick a smaller folder.",
        ))
    }

    /// The confirmation's "Initialize Anyway".
    pub(crate) fn confirm_git_init(&mut self, cx: &mut Context<Self>) {
        self.close_modal_window(ModalKind::ConfirmGitInit, cx);
        self.do_git_init(cx);
    }

    /// Body of the "Initialize Git Repository" confirmation window (Enter confirms, Escape
    /// cancels — the shared `ModalWindow` key handling).
    pub(crate) fn render_confirm_git_init_body(
        &mut self,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let cancel = btn_secondary("git-init-cancel", "Cancel").on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _e, _w, cx| {
                this.close_modal_window(ModalKind::ConfirmGitInit, cx);
            }),
        );
        let confirm = btn_primary("git-init-confirm", "Initialize Anyway").on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _e, _w, cx| this.confirm_git_init(cx)),
        );
        let (title, text) = self.commit.init_warning.unwrap_or_default();
        ui::confirm_body(title, text)
            .child(ui::modal_footer().child(cancel).child(confirm))
            .into_any_element()
    }

    /// `git init` the open project, then refresh so the full git UI comes to life.
    pub(crate) fn do_git_init(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        match git::Repo::init(&root) {
            Ok(_) => self.refresh(cx),
            Err(e) => self.fail("Initializing repository", e),
        }
        cx.notify();
    }
}

/// Stage `path` with the hunks in `excl` reverted to base (partial commit). The diff is
/// recomputed from disk here — commit time — not taken from the UI's cached model, so the
/// staged text always matches what's on disk. All-excluded → unstage; unreadable
/// (binary/deleted, which never show checkboxes) → whole-file stage.
fn stage_partial(
    repo: &Repo,
    path: &std::path::Path,
    excl: &std::collections::HashSet<usize>,
) -> git::Result<()> {
    let Ok(after) = repo.working_content(path) else {
        return repo.stage(path);
    };
    let before = repo.base_content(path).unwrap_or_default();
    let d = FileDiff::compute(&before, &after);
    if (0..d.hunks.len()).all(|i| excl.contains(&i)) {
        return repo.unstage(path);
    }
    repo.stage_content(path, &d.partial_new_content(|i| !excl.contains(&i)))
}

/// Changed-file path → its index in `files`, for O(1) per-row lookups while rendering a tree.
pub(crate) fn file_index(
    files: &[ChangedFile],
) -> std::collections::HashMap<&std::path::Path, usize> {
    files
        .iter()
        .enumerate()
        .map(|(i, f)| (f.path.as_path(), i))
        .collect()
}

/// Every folder holding changes → whether ALL of them are in `checked` (its tri-state
/// checkbox), in one pass over `files` — rather than rescanning every file per folder row,
/// per frame. Folders with no changes beneath are absent (render unticked).
pub(crate) fn folders_all_checked(
    files: &[ChangedFile],
    checked: &std::collections::HashSet<PathBuf>,
) -> std::collections::HashMap<PathBuf, bool> {
    let mut out: std::collections::HashMap<PathBuf, bool> = std::collections::HashMap::new();
    for f in files {
        let on = checked.contains(&f.path);
        for dir in f.path.ancestors().skip(1) {
            *out.entry(dir.to_path_buf()).or_insert(true) &= on;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{folders_all_checked, stage_partial};
    use crate::git::{ChangedFile, FileStatus};
    use std::path::PathBuf;

    /// Perf guard (CLAUDE.md "Performance regression tests"): the Commit/Rollback trees
    /// derive every folder's checkbox each frame — one pass over the changes, not a rescan
    /// of every file per folder row. A folder is ticked iff ALL changes beneath it are.
    #[test]
    fn perf_folder_ticks_in_one_pass() {
        let files: Vec<ChangedFile> = (0..20_000)
            .map(|i| ChangedFile {
                path: PathBuf::from(format!("pkg{}/mod{}/f{i}.rs", i % 40, i % 400)),
                old_path: None,
                status: FileStatus::Modified,
            })
            .collect();
        // Tick everything except one file under pkg0/mod0.
        let checked = files
            .iter()
            .map(|f| f.path.clone())
            .filter(|p| p != &PathBuf::from("pkg0/mod0/f0.rs"))
            .collect();
        let t = std::time::Instant::now();
        let ticks = folders_all_checked(&files, &checked);
        let dt = t.elapsed();
        assert_eq!(ticks.get(&PathBuf::from("pkg0/mod0")), Some(&false));
        assert_eq!(ticks.get(&PathBuf::from("pkg0")), Some(&false));
        assert_eq!(
            ticks.get(&PathBuf::new()),
            Some(&false),
            "the root sees the miss"
        );
        assert_eq!(ticks.get(&PathBuf::from("pkg1/mod1")), Some(&true));
        assert!(dt.as_secs_f32() < 2.0, "folder ticks took {dt:?}");
    }
    use crate::git::Repo;
    use std::collections::HashSet;
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    fn g(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(dir)
            .env("LC_ALL", "C")
            .args(args)
            .output()
            .unwrap_or_else(|e| panic!("git {args:?}: {e}"));
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// End-to-end partial commit: two separated edits, one unticked → the commit carries
    /// only the included hunk, the other edit stays on disk as a pending change.
    #[test]
    fn stage_partial_commits_only_the_included_hunks() {
        let work = std::env::temp_dir().join(format!("kyde-stagepart-{}", std::process::id()));
        let _ = fs::remove_dir_all(&work);
        fs::create_dir_all(&work).unwrap();
        g(&work, &["init", "-b", "main"]);
        g(&work, &["config", "user.email", "t@example.com"]);
        g(&work, &["config", "user.name", "Test"]);
        g(&work, &["config", "commit.gpgsign", "false"]);
        fs::write(work.join("f.txt"), "one\ntwo\nthree\nfour\nfive\n").unwrap();
        g(&work, &["add", "-A"]);
        g(&work, &["commit", "-m", "init"]);

        fs::write(work.join("f.txt"), "ONE\ntwo\nthree\nfour\nFIVE\n").unwrap();
        let repo = Repo::discover(&work).unwrap();
        // Hunk 0 = ONE, hunk 1 = FIVE; untick hunk 1.
        stage_partial(&repo, Path::new("f.txt"), &HashSet::from([1])).unwrap();
        repo.commit("partial").unwrap();
        assert_eq!(
            g(&work, &["show", "HEAD:f.txt"]),
            "ONE\ntwo\nthree\nfour\nfive\n"
        );
        assert_eq!(
            fs::read_to_string(work.join("f.txt")).unwrap(),
            "ONE\ntwo\nthree\nfour\nFIVE\n"
        );
        assert_eq!(
            repo.status().unwrap().len(),
            1,
            "the FIVE edit is still pending"
        );

        // Every hunk unticked → the file is unstaged, nothing of it in the next commit.
        fs::write(work.join("g.txt"), "x\n").unwrap();
        g(&work, &["add", "g.txt"]); // pre-staged, so unstaging is observable
        stage_partial(&repo, Path::new("f.txt"), &HashSet::from([0])).unwrap();
        repo.commit("rest").unwrap();
        assert_eq!(
            g(&work, &["show", "HEAD:f.txt"]),
            "ONE\ntwo\nthree\nfour\nfive\n",
            "an all-unticked file must not be committed"
        );

        let _ = fs::remove_dir_all(&work);
    }
}
