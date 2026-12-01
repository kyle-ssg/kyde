//! Fuzzy file finder + Find-in-Files + command palette — the transient `⌘P`/`⌘⇧F`/`⌘⇧A`
//! overlay (`FinderMode::Files|Content|Actions`). Crate-root child module.

use crate::*;

/// The finder as a window of its own (macOS): its width, the most it grows to, and the fixed
/// heights it is laid out with — the glass behind it is sized to exactly the same sum.
#[cfg(target_os = "macos")]
const OWN_W: f32 = 680.0;
#[cfg(target_os = "macos")]
const OWN_MAX_H: f32 = 480.0;
const OWN_HEAD_H: f32 = 54.0;
const OWN_STATUS_H: f32 = 30.0;
const OWN_ROW_H: f32 = 36.0;
const OWN_RADIUS: f32 = 22.0;

impl Kyde {
    /// The finder as an overlay in the main window.
    pub(crate) fn render_finder(
        &self,
        ui: &'static str,
        fs: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.finder_view(ui, fs, false, cx)
    }

    /// The finder's panel: as the overlay it has always been, or (`own`, macOS) laid out for a
    /// window of its own on glass — Spotlight's shape: a lens and the query, then tall rows
    /// whose highlight is a soft veil in a rounded pill.
    fn finder_view(
        &self,
        ui: &'static str,
        fs: gpui::Pixels,
        own: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme::get();
        // The text colour laid thinly: reads on glass whatever is behind it.
        let veil = |alpha: f32| kyde_color::Color { a: alpha, ..t.text };
        // gpui only tracks hover on *identified* elements, so each row needs an `.id()` or the
        // `.hover(...)` style never applies (the tree rows that hover all carry an id).
        // The finder panel itself is `bg_mid`, so the hover shade must be lighter
        // (`bg_light`) to be visible — `bg_mid` on `bg_mid` shows nothing.
        let row_base = |i: usize, sel: bool| {
            if own {
                // A click is ⏎ on that row, carried out in the main window.
                return div()
                    .id(("finder-row", i))
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_none()
                    .h(px(OWN_ROW_H))
                    .mx(px(8.0))
                    .px_3()
                    .rounded(px(10.0))
                    .text_color(t.text)
                    .when(sel, |d| d.bg(veil(0.12)))
                    .when(!sel, |d| d.hover(move |s| s.bg(veil(0.06))))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, window, cx| this.finder_pick(i, window, cx)),
                    );
            }
            ui::picker::row(("finder-row", i), sel, t.bg_light)
                .flex()
                .flex_row()
                .items_center()
                // Inset the rounded pill 2px from the panel edges so the hover/selected
                // background doesn't run into the corners.
                .mx(px(2.0))
                .px_3()
                .py_1()
                .text_color(t.text)
        };
        // Color changed files by their git status, matching the Browse tree / commit view
        // (issue #60). O(1) lookup per row — same map the tree builds per frame.
        let status_by_path: std::collections::HashMap<&PathBuf, FileStatus> =
            self.files.iter().map(|f| (&f.path, f.status)).collect();
        let rows: Vec<gpui::AnyElement> = match self.finder.mode {
            FinderMode::Files => self
                .finder
                .results
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let sel = i == self.finder.selected;
                    let name: SharedString = p.to_string_lossy().into_owned().into();
                    let name_color = status_by_path.get(p).map_or(t.text, |&s| status_color(s));
                    let pc = p.clone();
                    let icon = div()
                        .w(px(20.0))
                        .flex_none()
                        .mr(px(8.0))
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_end()
                        .child(badge_inner(file_badge(p), 0.0));
                    row_base(i, sel)
                        .child(icon)
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(name_color)
                                .child(name),
                        )
                        .when(!own, |d| {
                            d.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, window, cx| {
                                    this.open_file(pc.clone(), cx);
                                    this.mode = Mode::Browse;
                                    this.finder.open = false;
                                    window.focus(&this.focus_handle);
                                    cx.notify();
                                }),
                            )
                        })
                        .into_any_element()
                })
                .collect(),
            FinderMode::Content => self
                .finder
                .content_results
                .iter()
                .enumerate()
                .map(|(i, hit)| {
                    let sel = i == self.finder.selected;
                    let path = hit.path.clone();
                    let line = hit.line;
                    let loc: SharedString =
                        format!("{}:{}", hit.path.to_string_lossy(), hit.line).into();
                    // The matched line, trimmed + capped so a huge minified line can't blow up.
                    let snippet: SharedString = hit
                        .text
                        .trim_start()
                        .chars()
                        .take(200)
                        .collect::<String>()
                        .into();
                    let icon = div()
                        .w(px(20.0))
                        .flex_none()
                        .mr(px(8.0))
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_end()
                        .child(badge_inner(file_badge(&path), 0.0));
                    row_base(i, sel)
                        .child(icon)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(theme::font::family())
                                .child(snippet),
                        )
                        .child(
                            div()
                                .flex_none()
                                .ml(px(10.0))
                                .max_w(px(220.0))
                                .truncate()
                                .text_color(t.line_number)
                                .child(loc),
                        )
                        .when(!own, |d| {
                            d.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, window, cx| {
                                    this.finder.open = false;
                                    this.open_file_at_line(path.clone(), line, window, cx);
                                }),
                            )
                        })
                        .into_any_element()
                })
                .collect(),
            FinderMode::Actions => self
                .finder
                .action_results
                .iter()
                .enumerate()
                .map(|(row, &ai)| {
                    let (label, kind, key_action) = PALETTE[ai];
                    let sel = row == self.finder.selected;
                    // Right-aligned shortcut chip, when this action has a bound key.
                    let shortcut = (!key_action.is_empty())
                        .then(|| self.keymap.key_for(key_action))
                        .flatten()
                        .map(|k| {
                            div()
                                .px_2()
                                .bg(if own { veil(0.12) } else { t.bg_mid })
                                .rounded_md()
                                .text_color(if own { veil(0.6) } else { t.line_number })
                                .child(SharedString::from(pretty_key(&k)))
                        });
                    row_base(row, sel)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(SharedString::from(label)),
                        )
                        .children(shortcut)
                        .when(!own, |d| {
                            d.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, window, cx| {
                                    this.run_palette(kind, window, cx);
                                }),
                            )
                        })
                        .into_any_element()
                })
                .collect(),
            FinderMode::Scratch => self
                .finder
                .action_results
                .iter()
                .enumerate()
                .map(|(row, &li)| {
                    let (label, ext) = scratch::LANGS[li];
                    let sel = row == self.finder.selected;
                    let icon = div()
                        .w(px(20.0))
                        .flex_none()
                        .mr(px(8.0))
                        .flex()
                        .items_center()
                        .justify_end()
                        .child(badge_inner(
                            file_badge(std::path::Path::new(&format!("x.{ext}"))),
                            0.0,
                        ));
                    row_base(row, sel)
                        .child(icon)
                        .child(SharedString::from(label))
                        .when(!own, |d| {
                            d.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _e, window, cx| {
                                    this.create_scratch(ext, window, cx);
                                }),
                            )
                        })
                        .into_any_element()
                })
                .collect(),
        };

        if own {
            // Content search: how many matches, under the query.
            let status = (matches!(self.finder.mode, FinderMode::Content)
                && !self.finder.query.read(cx).text().is_empty())
            .then(|| {
                let n = self.finder.content_results.len();
                SharedString::from(if n == 0 {
                    "No matches".to_string()
                } else {
                    format!("{n} match{}", if n == 1 { "" } else { "es" })
                })
            });
            return div()
                .key_context("FileFinder")
                .on_action(cx.listener(Self::finder_up))
                .on_action(cx.listener(Self::finder_down))
                // ⏎ and ⎋ are carried out in the main window: this one is about to close, and
                // isn't where a file opens or the keyboard goes back to.
                .on_action(cx.listener(|this, _: &FinderConfirm, window, cx| {
                    this.in_main_window(window, cx, |k, window, cx| {
                        k.finder_confirm(&FinderConfirm, window, cx);
                    });
                }))
                .on_action(cx.listener(|this, _: &FinderClose, window, cx| {
                    this.in_main_window(window, cx, |k, window, cx| {
                        k.finder_close(&FinderClose, window, cx);
                    });
                }))
                .w_full()
                .h(px(self.finder_own_height(cx)))
                .flex()
                .flex_col()
                .rounded(px(OWN_RADIUS))
                .overflow_hidden()
                .font_family(ui)
                .text_size(fs + px(1.0))
                .text_color(t.text)
                .child(
                    div()
                        .flex_none()
                        .h(px(OWN_HEAD_H))
                        .mx_4()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(
                            svg()
                                .path("icons/search.svg")
                                .size(px(20.0))
                                .flex_none()
                                .text_color(veil(0.5)),
                        )
                        .child(div().flex_1().min_w_0().child(self.finder.query.clone())),
                )
                .when_some(status, |d, label| {
                    d.child(
                        div()
                            .flex_none()
                            .h(px(OWN_STATUS_H))
                            .mx_4()
                            .flex()
                            .items_center()
                            .border_t_1()
                            .border_color(veil(0.1))
                            .text_color(veil(0.5))
                            .child(label),
                    )
                })
                .when(!rows.is_empty(), |d| {
                    d.child(
                        div()
                            .id("finder-results")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .py_2()
                            .gap(px(2.0))
                            .border_t_1()
                            .border_color(veil(0.1))
                            .children(rows),
                    )
                })
                // A click on the panel isn't a click away from it.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .into_any_element();
        }

        let modal = div()
            .key_context("FileFinder")
            .on_action(cx.listener(Self::finder_up))
            .on_action(cx.listener(Self::finder_down))
            .on_action(cx.listener(Self::finder_confirm))
            .on_action(cx.listener(Self::finder_close))
            .w(px(640.0))
            .max_h(px(440.0))
            .flex()
            .flex_col()
            .bg(theme::get().bg_mid)
            .border_1()
            .border_color(theme::get().bg_light)
            .rounded_md()
            .shadow_lg()
            .font_family(ui)
            .text_size(fs)
            .child(
                div()
                    .p_2()
                    .border_b_1()
                    .border_color(theme::get().divider)
                    .child(self.finder.query.clone()),
            )
            .when(
                matches!(self.finder.mode, FinderMode::Content)
                    && !self.finder.query.read(cx).text().is_empty(),
                |d| {
                    let n = self.finder.content_results.len();
                    let files = self
                        .finder
                        .content_results
                        .iter()
                        .map(|h| &h.path)
                        .collect::<std::collections::HashSet<_>>()
                        .len();
                    let label: SharedString = if n == 0 {
                        "No matches".into()
                    } else {
                        format!(
                            "{n} match{} in {files} file{}",
                            if n == 1 { "" } else { "es" },
                            if files == 1 { "" } else { "s" }
                        )
                        .into()
                    };
                    d.child(
                        div()
                            .px_3()
                            .py_1()
                            .border_b_1()
                            .border_color(t.divider)
                            .text_color(t.line_number)
                            .child(label),
                    )
                },
            )
            .child(
                div()
                    .id("finder-results")
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    // 2px vertical gap between the rounded rows, matching their 2px side inset.
                    .gap(px(2.0))
                    .children(rows),
            )
            // Clicks inside the panel must not reach the backdrop (which would close the finder
            // right after a row's handler ran — breaking palette actions that re-open a finder).
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        overlay(cx, true).child(modal).into_any_element()
    }

    /// How tall the finder's own-window panel is: its fixed parts added up, to the most it
    /// grows to. The glass behind it is given the same height.
    fn finder_own_height(&self, cx: &App) -> f32 {
        let n = match self.finder.mode {
            FinderMode::Files => self.finder.results.len(),
            FinderMode::Content => self.finder.content_results.len(),
            FinderMode::Actions | FinderMode::Scratch => self.finder.action_results.len(),
        };
        let status = if matches!(self.finder.mode, FinderMode::Content)
            && !self.finder.query.read(cx).text().is_empty()
        {
            OWN_STATUS_H
        } else {
            0.0
        };
        // Rows, the 2px between them, the list's padding and its hairline.
        #[allow(clippy::cast_precision_loss)] // a row count
        let list = if n == 0 {
            0.0
        } else {
            n as f32 * (OWN_ROW_H + 2.0) - 2.0 + 16.0 + 1.0
        };
        #[cfg(target_os = "macos")]
        let most = OWN_MAX_H;
        #[cfg(not(target_os = "macos"))]
        let most = f32::MAX;
        (OWN_HEAD_H + status + list).min(most)
    }

    /// A row clicked in the finder's own window: ⏎ on that row.
    fn finder_pick(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.finder.selected = row;
        self.in_main_window(window, cx, |k, window, cx| {
            k.finder_confirm(&FinderConfirm, window, cx);
        });
    }

    /// Run `f` in the main window. From any other of Kyde's windows that takes a hop (it runs
    /// once this event is over); in the main window, or with none known, it runs now.
    pub(crate) fn in_main_window(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        match self.main_window {
            Some(main) if main != window.window_handle() => {
                let this = cx.entity();
                cx.defer(move |cx| {
                    let _ = main.update(cx, |_, window, cx| {
                        this.update(cx, |k, cx| f(k, window, cx));
                    });
                });
            }
            _ => f(self, window, cx),
        }
    }

    // ── finder ────────────────────────────────────────────────────
    /// Debounced, background Find-in-Files. `git grep` on a large repo is far too expensive
    /// to run synchronously per keystroke (a 1-char query took ~20s / 29MB on a 2.7k-file
    /// repo and froze the UI). So: enforce a minimum query length, debounce keystroke bursts,
    /// run the grep off the UI thread, and apply results only if no newer keystroke
    /// superseded this one (generation check, like the diff-edit autosave).
    pub(crate) fn schedule_content_search(&mut self, cx: &mut Context<Self>) {
        let q = self.finder.query.read(cx).text().trim().to_string();
        self.finder.search_gen = self.finder.search_gen.wrapping_add(1);
        let gen = self.finder.search_gen;
        self.finder.selected = 0;
        // Too short → clear immediately, never grep (matches almost every line in the repo).
        if q.len() < CONTENT_MIN_QUERY {
            self.finder.content_results = Vec::new();
            cx.notify();
            return;
        }
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(CONTENT_SEARCH_DEBOUNCE)
                .await;
            // Superseded by a newer keystroke during the debounce window? Skip the grep.
            if this
                .update(cx, |this, _| this.finder.search_gen)
                .unwrap_or(gen)
                != gen
            {
                return;
            }
            let hits = cx
                .background_executor()
                .spawn(async move {
                    Repo::discover(&root)
                        .map(|r| r.grep(&q))
                        .unwrap_or_default()
                })
                .await;
            this.update(cx, |this, cx| {
                // Apply only if still the latest search and the finder's still in Content mode.
                if this.finder.search_gen == gen
                    && this.finder.open
                    && this.finder.mode == FinderMode::Content
                {
                    this.finder.content_results = hits
                        .into_iter()
                        .map(|(path, line, text)| ContentHit { path, line, text })
                        .collect();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn recompute_finder(&mut self, cx: &Context<Self>) {
        let q = self.finder.query.read(cx).text().to_string();
        let matcher = SkimMatcherV2::default();
        self.finder.selected = 0;
        match self.finder.mode {
            FinderMode::Files => {
                let mut scored: Vec<(i64, &PathBuf)> = self
                    .browse
                    .all_files
                    .iter()
                    .filter_map(|p| {
                        let s = p.to_string_lossy();
                        if q.is_empty() {
                            Some((0, p))
                        } else {
                            matcher.fuzzy_match(&s, &q).map(|sc| (sc, p))
                        }
                    })
                    .collect();
                scored.sort_by_key(|x| std::cmp::Reverse(x.0));
                self.finder.results = scored
                    .into_iter()
                    .take(FINDER_RESULT_CAP)
                    .map(|(_, p)| p.clone())
                    .collect();
            }
            FinderMode::Actions => {
                // "Reveal in Finder/Terminal" only make sense with an active/selected file.
                let have_file =
                    self.browse.open_path.is_some() || self.browse.selected_path.is_some();
                let mut scored: Vec<(i64, usize)> = PALETTE
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, a, _))| {
                        have_file
                            || !matches!(
                                a,
                                PaletteAction::RevealInFinder
                                    | PaletteAction::RevealInTerminal
                                    | PaletteAction::LocalHistory
                            )
                    })
                    // "Save File As…" saves the open file, so it needs one on screen.
                    .filter(|(_, (_, a, _))| {
                        !matches!(a, PaletteAction::SaveAs) || self.file_menu_target().is_some()
                    })
                    // Local History actions additionally need its store (enabled +
                    // project open); Clear works project-wide, no file required.
                    .filter(|(_, (_, a, _))| {
                        !matches!(
                            a,
                            PaletteAction::LocalHistory | PaletteAction::ClearLocalHistory
                        ) || self.lh.store.is_some()
                    })
                    .filter_map(|(i, (label, _, _))| {
                        if q.is_empty() {
                            Some((0, i))
                        } else {
                            matcher.fuzzy_match(label, &q).map(|sc| (sc, i))
                        }
                    })
                    .collect();
                scored.sort_by_key(|x| std::cmp::Reverse(x.0));
                self.finder.action_results = scored.into_iter().map(|(_, i)| i).collect();
            }
            FinderMode::Content => {
                // Literal (non-fuzzy) full-text search via `git grep`. Empty query → no hits.
                self.finder.content_results = if q.is_empty() {
                    Vec::new()
                } else {
                    self.repo()
                        .map(|r| r.grep(&q))
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(path, line, text)| ContentHit { path, line, text })
                        .collect()
                };
            }
            FinderMode::Scratch => {
                let mut scored: Vec<(i64, usize)> = scratch::LANGS
                    .iter()
                    .enumerate()
                    .filter_map(|(i, (label, _))| {
                        if q.is_empty() {
                            Some((0, i))
                        } else {
                            matcher.fuzzy_match(label, &q).map(|sc| (sc, i))
                        }
                    })
                    .collect();
                scored.sort_by_key(|x| std::cmp::Reverse(x.0));
                self.finder.action_results = scored.into_iter().map(|(_, i)| i).collect();
            }
        }
    }

    pub(crate) fn open_finder(
        &mut self,
        mode: FinderMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finder.mode = mode;
        self.finder.open = true;
        let placeholder = match mode {
            FinderMode::Files => "Type to search files…",
            FinderMode::Content => "Type to search file contents…",
            FinderMode::Actions => "Type to search actions…",
            FinderMode::Scratch => "Pick a language…",
        };
        self.finder.query.update(cx, |e, cx| {
            e.placeholder = placeholder.into();
            e.set_content(String::new(), Lang::PlainText, cx);
        });
        self.recompute_finder(cx);
        let handle = self.finder.query.read(cx).focus_handle.clone();
        window.focus(&handle);
        // First open: the input element isn't in the tree yet, so also focus next frame.
        window.defer(cx, move |window, _cx| window.focus(&handle));
        cx.notify();
    }

    pub(crate) fn act_go_to_file(
        &mut self,
        _: &GoToFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_finder(FinderMode::Files, window, cx);
    }

    pub(crate) fn act_find_in_files(
        &mut self,
        _: &FindInFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_finder(FinderMode::Content, window, cx);
    }

    pub(crate) fn act_actions(&mut self, _: &Actions, window: &mut Window, cx: &mut Context<Self>) {
        self.open_finder(FinderMode::Actions, window, cx);
    }

    /// Open `rel` in the editor, switch to Browse, select the 1-based `line`, and scroll
    /// it near the top — used by the Find-in-Files results to jump straight to a match.
    pub(crate) fn open_file_at_line(
        &mut self,
        rel: PathBuf,
        line: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_file(rel, cx);
        self.mode = Mode::Browse;
        let line0 = line.saturating_sub(1) as usize;
        self.browse.editor.update(cx, |e, cx| {
            // Compute the line's byte range first (immutable borrow), then select it.
            let range = {
                let text = e.text();
                let start: usize = text.split_inclusive('\n').take(line0).map(str::len).sum();
                let len = text[start..].find('\n').unwrap_or(text.len() - start);
                start..start + len
            };
            e.select_range(range, cx);
        });
        // Scroll so the target line sits a few rows below the top (negative offset = down).
        let lh = editor::line_height_px();
        let y = -(line0.saturating_sub(SCROLL_CONTEXT_ROWS) as f32) * lh;
        let sh = self.browse.editor_scroll.clone();
        window.defer(cx, move |_w, _cx| {
            sh.set_offset(gpui::point(gpui::px(0.0), gpui::px(y)));
        });
        window.focus(&self.focus_handle);
        cx.notify();
    }

    pub(crate) fn run_palette(
        &mut self,
        a: PaletteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finder.open = false;
        match a {
            PaletteAction::GoToFile => self.open_finder(FinderMode::Files, window, cx),
            PaletteAction::FindInFiles => self.open_finder(FinderMode::Content, window, cx),
            PaletteAction::NewScratch => self.open_finder(FinderMode::Scratch, window, cx),
            PaletteAction::CommitView => self.enter_commit(cx),
            PaletteAction::Push => self.act_push(&GitPush, window, cx),
            PaletteAction::Pull => self.act_pull(&GitPull, window, cx),
            PaletteAction::Fetch if self.is_git => self.do_fetch(cx),
            PaletteAction::Fetch => {}
            // The log with the keyboard in its commit list (↑↓ walk, → into the files).
            PaletteAction::HistoryView => {
                self.switch_mode(Mode::History, cx);
                window.focus(&self.history.list_focus);
            }
            PaletteAction::BrowseView => {
                self.mode = Mode::Browse;
                window.focus(&self.browse.tree_focus);
                cx.notify();
            }
            PaletteAction::SelectInTree => {
                window.focus(&self.browse.tree_focus);
                self.reveal_in_tree(cx);
            }
            PaletteAction::Rollback => {
                window.focus(&self.focus_handle);
                self.open_rollback_path(PathBuf::new(), cx);
            }
            PaletteAction::Settings => {
                self.onboarding.choice = self.keymap.preset;
                self.onboarding.open = true;
                window.focus(&self.focus_handle);
                cx.notify();
            }
            PaletteAction::SaveAs => {
                window.focus(&self.focus_handle);
                self.act_save_as(&SaveFileAs, window, cx);
            }
            PaletteAction::RevealInFinder => {
                window.focus(&self.focus_handle);
                if let Some(p) = self
                    .browse
                    .open_path
                    .clone()
                    .or_else(|| self.browse.selected_path.clone())
                {
                    self.reveal_in_os(&p, cx);
                }
            }
            PaletteAction::RevealInTerminal => {
                window.focus(&self.focus_handle);
                if let Some(p) = self
                    .browse
                    .open_path
                    .clone()
                    .or_else(|| self.browse.selected_path.clone())
                {
                    self.reveal_in_terminal(&p, cx);
                }
            }
            PaletteAction::Plugins => {
                self.open_modal_window(ModalKind::Plugins, "Language Plugins", 520.0, 560.0, cx);
            }
            PaletteAction::Changelog => {
                self.open_changelog(cx);
            }
            PaletteAction::Fonts => {
                self.open_modal_window(ModalKind::Fonts, "Fonts", 760.0, 620.0, cx);
            }
            PaletteAction::SortLines => {
                window.focus(&self.focus_handle);
                self.sort_selected_lines(cx);
            }
            PaletteAction::SortKeys => {
                window.focus(&self.focus_handle);
                self.sort_object_keys_at_caret(cx);
            }
            PaletteAction::Reformat => {
                window.focus(&self.focus_handle);
                self.reformat_code(cx);
            }
            PaletteAction::NavBack => {
                window.focus(&self.focus_handle);
                self.nav_back(cx);
            }
            PaletteAction::NavForward => {
                window.focus(&self.focus_handle);
                self.nav_forward(cx);
            }
            PaletteAction::LocalHistory => {
                window.focus(&self.focus_handle);
                if let Some(p) = self
                    .browse
                    .open_path
                    .clone()
                    .or_else(|| self.browse.selected_path.clone())
                {
                    self.open_local_history(p, cx);
                }
            }
            PaletteAction::ClearLocalHistory => {
                window.focus(&self.focus_handle);
                self.open_clear_local_history(cx);
            }
        }
    }

    pub(crate) fn finder_close(
        &mut self,
        _: &FinderClose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finder.open = false;
        window.focus(&self.focus_handle);
        cx.notify();
    }

    pub(crate) fn finder_up(&mut self, _: &FinderUp, _: &mut Window, cx: &mut Context<Self>) {
        self.finder.selected = ui::picker::nav_up(self.finder.selected);
        cx.notify();
    }

    pub(crate) fn finder_down(&mut self, _: &FinderDown, _: &mut Window, cx: &mut Context<Self>) {
        let len = match self.finder.mode {
            FinderMode::Files => self.finder.results.len(),
            FinderMode::Content => self.finder.content_results.len(),
            FinderMode::Actions | FinderMode::Scratch => self.finder.action_results.len(),
        };
        self.finder.selected = ui::picker::nav_down(self.finder.selected, len);
        cx.notify();
    }

    pub(crate) fn finder_confirm(
        &mut self,
        _: &FinderConfirm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.finder.mode {
            FinderMode::Files => {
                if let Some(p) = self.finder.results.get(self.finder.selected).cloned() {
                    self.open_file(p, cx);
                    self.mode = Mode::Browse;
                }
                self.finder.open = false;
                window.focus(&self.focus_handle);
                cx.notify();
            }
            FinderMode::Content => {
                if let Some(hit) = self
                    .finder
                    .content_results
                    .get(self.finder.selected)
                    .cloned()
                {
                    self.finder.open = false;
                    self.open_file_at_line(hit.path, hit.line, window, cx);
                } else {
                    self.finder.open = false;
                    window.focus(&self.focus_handle);
                }
                cx.notify();
            }
            FinderMode::Actions => {
                if let Some(&i) = self.finder.action_results.get(self.finder.selected) {
                    self.run_palette(PALETTE[i].1, window, cx);
                } else {
                    self.finder.open = false;
                    window.focus(&self.focus_handle);
                    cx.notify();
                }
            }
            FinderMode::Scratch => {
                let ext = self
                    .finder
                    .action_results
                    .get(self.finder.selected)
                    .map(|&i| scratch::LANGS[i].1);
                self.finder.open = false;
                window.focus(&self.focus_handle);
                if let Some(ext) = ext {
                    self.create_scratch(ext, window, cx);
                } else {
                    cx.notify();
                }
            }
        }
    }
}

// ── macOS: the finder in a window of its own, on glass ──────────────────────────────────
//
// A panel drawn inside the main window can't be glass: what's behind it is the same layer.
// So on macOS the finder (Go to File, Find in Files, Actions, the scratch-language picker) is
// a small borderless window over the main one, with the system's Liquid Glass behind it
// (`platform::glass::install_panel`) — what Spotlight is. It closes when it stops being the
// active window, and everything picked in it is carried out in the main window
// (`Kyde::in_main_window`).

/// Whether opening the finder's own window failed once this run: it is an overlay from then.
#[cfg(target_os = "macos")]
static OWN_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "macos")]
impl Kyde {
    /// Whether the finder gets its own window: on a macOS with Liquid Glass. Tests and
    /// screenshot runs keep the overlay, which they drive and photograph in the main window
    /// (a run can ask for the window with `KYDE_SHOT_OWN_FINDER`).
    pub(crate) fn finder_has_own_window(&self) -> bool {
        !cfg!(test)
            && (std::env::var_os("KYDE_SHOT").is_none()
                || std::env::var_os("KYDE_SHOT_OWN_FINDER").is_some())
            && platform::glass::has_glass()
            && !OWN_FAILED.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Open the finder's window if it isn't open (or opening): centred over the main window,
    /// a little below its top, with the query focused.
    pub(crate) fn ensure_finder_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.finder.own_window {
            return;
        }
        self.finder.own_window = true;
        let main = window.bounds();
        let size = gpui::size(px(OWN_W), px(OWN_MAX_H));
        let bounds = Bounds {
            origin: gpui::point(
                main.origin.x + (main.size.width - size.width) / 2.0,
                main.origin.y + main.size.height * 0.16,
            ),
            size,
        };
        let display = window.display(cx).map(|d| d.id());
        let kyde = cx.entity();
        cx.spawn(async move |this, cx| {
            let opened = cx.update(|cx| {
                cx.open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        titlebar: None,
                        focus: true,
                        show: true,
                        kind: gpui::WindowKind::PopUp,
                        is_movable: false,
                        is_resizable: false,
                        is_minimizable: false,
                        display_id: display,
                        window_background: gpui::WindowBackgroundAppearance::Transparent,
                        app_id: Some(APP_ID.into()),
                        ..Default::default()
                    },
                    {
                        let kyde = kyde.clone();
                        move |window, cx| cx.new(|cx| FinderWindow::new(kyde.clone(), window, cx))
                    },
                )
            });
            let ok = match opened {
                Ok(Ok(handle)) => handle
                    .update(cx, |view, window, cx| {
                        platform::glass::install_panel(window, OWN_RADIUS);
                        let query = view
                            .kyde
                            .read(cx)
                            .finder
                            .query
                            .read(cx)
                            .focus_handle
                            .clone();
                        window.focus(&query);
                        cx.activate(true);
                    })
                    .is_ok(),
                _ => false,
            };
            if !ok {
                // No window: the finder is the overlay it is everywhere else.
                OWN_FAILED.store(true, std::sync::atomic::Ordering::Relaxed);
                let _ = this.update(cx, |k, cx| {
                    k.finder.own_window = false;
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

/// The finder's own window (macOS): the panel, laid out by `Kyde::finder_view`, on glass sized
/// to it. It follows the finder's state: gone as soon as the finder is closed.
#[cfg(target_os = "macos")]
pub(crate) struct FinderWindow {
    kyde: Entity<Kyde>,
    _subs: [gpui::Subscription; 2],
}

#[cfg(target_os = "macos")]
impl FinderWindow {
    fn new(kyde: Entity<Kyde>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let follow = cx.observe(&kyde, |_, _, cx| cx.notify());
        // Clicking anywhere else — the main window, another app — closes it, as a click on the
        // overlay's backdrop does.
        let away = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.kyde.update(cx, |k, cx| {
                    if k.finder.open {
                        k.finder.open = false;
                        cx.notify();
                    }
                });
            }
        });
        Self {
            kyde,
            _subs: [follow, away],
        }
    }
}

#[cfg(target_os = "macos")]
impl Render for FinderWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        platform::glass::set_window_dark(window, chrome::theme_dark());
        let kyde = self.kyde.clone();
        if !kyde.read(cx).finder.open {
            // Closed (a pick, ⎋, a click away): this window goes with it.
            kyde.update(cx, |k, _| k.finder.own_window = false);
            platform::glass::set_panel_height(0.0);
            window.defer(cx, |window, _| window.remove_window());
            return div().into_any_element();
        }
        let ui = theme::font::ui_family();
        let fs = px(theme::get().ui_font_size);
        let (panel, height) = kyde.update(cx, |k, kcx| {
            (k.finder_view(ui, fs, true, kcx), k.finder_own_height(kcx))
        });
        // The glass is exactly as tall as the panel drawn over it; the rest of the window is
        // empty, and a click there is a click away.
        platform::glass::set_panel_height(height);
        div()
            .size_full()
            .on_mouse_down(MouseButton::Left, {
                let kyde = kyde.clone();
                move |_, _, cx| {
                    kyde.update(cx, |k, cx| {
                        k.finder.open = false;
                        cx.notify();
                    });
                }
            })
            .child(panel)
            .into_any_element()
    }
}
