//! The Clean Up window's approved pull requests: your own open ones across every project,
//! merged in one click. Merging has its own button, apart from the window's: the list lands
//! after the window opens, and nothing that was already under the pointer may turn into a
//! merge. Once merged, a worktree with nothing left in it gets ticked below
//! (`agents_apply_merged`).

use super::*;
use kyde_git::github::ApprovedPr;
use std::collections::HashSet;

impl Kyde {
    /// Ask GitHub for your approved pull requests in every project, side by side, for the
    /// Clean Up window. All land at once, so the list holds still under the pointer. Left
    /// alone while the ones in it are being merged.
    pub(crate) fn agents_read_approved(&mut self, cx: &mut Context<Self>) {
        if self.agents.approved.checking || self.agents_merging() {
            return;
        }
        self.agents.approved = ApprovedList::default();
        // No `gh` from a test run: tests hand `agents_set_approved` what it would find.
        if cfg!(test) {
            return;
        }
        let spaces: Vec<PathBuf> = self
            .agents
            .cfg
            .spaces
            .iter()
            .filter(|s| !s.scratch && self.agents.git_spaces.contains(&s.path))
            .map(|s| s.path.clone())
            .collect();
        if spaces.is_empty() {
            return;
        }
        self.agents.approved.checking = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    crate::agents::per_worktree(spaces, |space| {
                        kyde_git::github::approved_prs(space).map_err(|e| e.to_string())
                    })
                })
                .await;
            this.update(cx, |this, cx| this.agents_set_approved(found, cx))
                .ok();
        })
        .detach();
    }

    /// Each project's approved pull requests are in: list them. Two projects in one
    /// repository list its pull requests once.
    pub(crate) fn agents_set_approved(
        &mut self,
        found: Vec<(PathBuf, Result<Vec<ApprovedPr>, String>)>,
        cx: &mut Context<Self>,
    ) {
        let mut list = ApprovedList::default();
        let mut seen = HashSet::new();
        for (space, r) in found {
            match r {
                Ok(prs) => {
                    for pr in prs {
                        if seen.insert(pr.pr.url.clone()) {
                            list.rows.push(ApprovedRow {
                                space: space.clone(),
                                pr,
                                ticked: None,
                                merge: MergeStep::Offered,
                            });
                        }
                    }
                }
                Err(e) => list
                    .failed
                    .push((space, crate::agents::git_reason(&e).to_string())),
            }
        }
        self.agents.approved = list;
        cx.notify();
    }

    /// Why approved pull request `pr` isn't ticked for you, though GitHub may take it — or
    /// why GitHub won't. `None`: good to go.
    fn agents_merge_caution(&self, space: &Path, pr: &ApprovedPr) -> Option<String> {
        if let Some(why) = pr.block {
            return Some(why.into());
        }
        match check_outcome(&pr.checks) {
            CheckOutcome::Fail => return Some("Checks are failing".into()),
            CheckOutcome::Pending if !pr.checks.is_empty() => {
                return Some("Checks are still running".into());
            }
            _ => {}
        }
        // Stacked: merged now, its work would go into the other branch.
        if !pr.into_default {
            return Some(format!("Goes into {}, not the default branch", pr.base));
        }
        let left = self
            .agents_pr_worktree(space, &pr.pr)
            .and_then(|wt| self.agents.git.get(&wt))
            .is_some_and(|g| g.changed > 0 || g.ahead > 0);
        left.then(|| "Its worktree has work that isn't pushed".into())
    }

    /// Whether `r` is ticked: as you left it, else when nothing's in the way.
    fn agents_merge_ticked(&self, r: &ApprovedRow) -> bool {
        r.ticked
            .unwrap_or_else(|| self.agents_merge_caution(&r.space, &r.pr).is_none())
    }

    /// Whether any approved pull request is being merged, or waiting its turn.
    pub(crate) fn agents_merging(&self) -> bool {
        self.agents
            .approved
            .rows
            .iter()
            .any(|r| matches!(r.merge, MergeStep::Queued | MergeStep::Merging))
    }

    /// The Merge button: merge every ticked pull request — projects side by side, each one's
    /// oldest first, one after another (a merge moves the base the next one goes into).
    pub(crate) fn agents_merge_approved(&mut self, cx: &mut Context<Self>) {
        if self.agents_merging() {
            return;
        }
        let rows = &self.agents.approved.rows;
        let ticked: Vec<bool> = rows.iter().map(|r| self.agents_merge_ticked(r)).collect();
        let mut queues: Vec<(PathBuf, Vec<ApprovedPr>)> = Vec::new();
        for (r, ticked) in self.agents.approved.rows.iter_mut().zip(ticked) {
            if !ticked {
                continue;
            }
            r.merge = MergeStep::Queued;
            match queues.last_mut() {
                Some((space, prs)) if *space == r.space => prs.push(r.pr.clone()),
                _ => queues.push((r.space.clone(), vec![r.pr.clone()])),
            }
        }
        cx.notify();
        // No `gh` from a test run: tests tell `agents_merge_step` how each one went.
        if cfg!(test) {
            return;
        }
        for (space, prs) in queues {
            cx.spawn(async move |this, cx| {
                for pr in prs {
                    let n = pr.pr.number;
                    this.update(cx, |this, cx| {
                        this.agents_merge_step(&space, n, MergeStep::Merging, cx);
                    })
                    .ok();
                    let dir = space.clone();
                    let r =
                        cx.background_executor()
                            .spawn(async move {
                                kyde_git::github::merge(&dir, n, pr.method, &pr.head_oid)
                            })
                            .await;
                    let step = match r {
                        Ok(()) => MergeStep::Merged,
                        Err(e) => {
                            MergeStep::Refused(crate::agents::git_reason(&e.to_string()).into())
                        }
                    };
                    this.update(cx, |this, cx| this.agents_merge_step(&space, n, step, cx))
                        .ok();
                }
            })
            .detach();
        }
    }

    /// Merging `space`'s pull request `n` got to `step`. After the last one, say how it all
    /// went under the sidebar (the window may be closed by now), and re-read what's merged.
    pub(crate) fn agents_merge_step(
        &mut self,
        space: &Path,
        n: u64,
        step: MergeStep,
        cx: &mut Context<Self>,
    ) {
        if let Some(r) = self
            .agents
            .approved
            .rows
            .iter_mut()
            .find(|r| r.space == space && r.pr.pr.number == n)
        {
            if matches!(step, MergeStep::Merged | MergeStep::Refused(_)) {
                r.ticked = Some(false);
            }
            r.merge = step;
        }
        cx.notify();
        if self.agents_merging() {
            return;
        }
        let rows = &self.agents.approved.rows;
        let merged: Vec<&ApprovedRow> = rows
            .iter()
            .filter(|r| r.merge == MergeStep::Merged)
            .collect();
        let mut said = Vec::new();
        if !merged.is_empty() {
            said.push(format!(
                "Merged {} pull request{}",
                merged.len(),
                if merged.len() == 1 { "" } else { "s" }
            ));
        }
        said.extend(rows.iter().filter_map(|r| match &r.merge {
            MergeStep::Refused(why) => Some(format!("Couldn't merge #{}: {why}", r.pr.pr.number)),
            _ => None,
        }));
        let spaces: HashSet<PathBuf> = merged.iter().map(|r| r.space.clone()).collect();
        self.agents.note = Some(said.join(" · "));
        if spaces.is_empty() || cfg!(test) {
            return;
        }
        self.agents_read_merged(&spaces, cx);
        self.agents_refresh_gh(SideTab::Prs, true, cx);
    }

    /// The approved pull requests' part of the Clean Up window: its heading with the Merge
    /// button — there from the start, so it never lands under the pointer — and a row each.
    pub(crate) fn render_approved(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = theme::get();
        let fs = t.ui_font_size;
        let list = &self.agents.approved;
        let merging = self.agents_merging();
        let n = list
            .rows
            .iter()
            .filter(|r| self.agents_merge_ticked(r))
            .count();
        let label: SharedString = if merging {
            "Merging…".into()
        } else if n == 0 {
            "Merge".into()
        } else {
            format!("Merge {n}").into()
        };
        let off = merging || n == 0;
        let merge = btn_primary_state("approved-merge", label, off).when(!off, |b| {
            b.on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.agents_merge_approved(cx)),
            )
        });
        let note = |text: String| {
            div()
                .px_2()
                .text_size(px(fs - 1.0))
                .text_color(t.line_number)
                .child(text)
        };
        let mut out = vec![div()
            .flex()
            .flex_row()
            .items_center()
            .px_2()
            .child(
                div()
                    .flex_1()
                    .text_color(t.secondary_text)
                    .child("Your approved pull requests"),
            )
            .child(merge)
            .into_any_element()];
        if list.checking {
            out.push(note("Checking GitHub…".into()).into_any_element());
        } else if list.rows.is_empty() && list.failed.is_empty() {
            out.push(note("None waiting to be merged.".into()).into_any_element());
        }
        for (i, r) in list.rows.iter().enumerate() {
            let caution = self.agents_merge_caution(&r.space, &r.pr);
            let how = merge_labels(r.pr.method).0;
            let (line, danger) = match &r.merge {
                MergeStep::Queued => ("Waiting its turn…".to_string(), false),
                MergeStep::Merging => ("Merging…".into(), false),
                MergeStep::Merged => ("Merged".into(), false),
                MergeStep::Refused(why) => (format!("GitHub said no: {why}"), true),
                MergeStep::Offered => match &caution {
                    Some(why) if r.pr.block.is_some() => (why.clone(), false),
                    Some(why) => (format!("{why} · {how}"), true),
                    None if r.pr.checks.is_empty() => (format!("No checks · {how}"), false),
                    None => (format!("All checks have passed · {how}"), false),
                },
            };
            // GitHub would refuse it, or it's on its way.
            let fixed = r.pr.block.is_some()
                || !matches!(r.merge, MergeStep::Offered | MergeStep::Refused(_));
            let ticked = self.agents_merge_ticked(r);
            let row = cleanup_row(
                format!("approved-{i}").into(),
                ticked,
                format!("#{} {}", r.pr.pr.number, r.pr.pr.title),
                leaf_name(&r.space),
                line,
                danger,
            );
            out.push(if fixed {
                row.cursor_default()
                    .when(r.pr.block.is_some(), |d| d.opacity(0.6))
                    .into_any_element()
            } else {
                row.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, _w, cx| {
                        if let Some(r) = this.agents.approved.rows.get_mut(i) {
                            r.ticked = Some(!ticked);
                        }
                        cx.notify();
                    }),
                )
                .into_any_element()
            });
        }
        for (space, why) in &list.failed {
            out.push(
                note(format!("Couldn't check {}: {why}", leaf_name(space)))
                    .text_color(t.status_conflict)
                    .into_any_element(),
            );
        }
        out
    }
}
