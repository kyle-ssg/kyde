//! The monitor of Kyde's own Claude calls — the `claude -p` runs it makes with no prompt of
//! yours behind them (`agents::ask_small_model`, which records each one): a line along the
//! sidebar's foot with what they took of your week, and a window with the detail and the
//! switch that stops them.

use super::*;
use kyde_config::claude_usage::{self as usage, Spend};

impl Kyde {
    /// Read the monitor's figures a few seconds after launch, out of its way.
    pub(crate) fn agents_read_own_use_soon(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            this.update(cx, Kyde::agents_read_own_use).ok();
        })
        .detach();
    }

    /// Read the monitor's figures again, off the UI thread: the week's calls from their record,
    /// and — while they cost something — what Claude Code spent on this Mac this week, from its
    /// transcripts (only what's been written since the last read).
    pub(crate) fn agents_read_own_use(&mut self, cx: &mut Context<Self>) {
        let own = &mut self.agents.own_use;
        // Never your Claude transcripts from tests.
        if own.reading || cfg!(test) {
            return;
        }
        own.reading = true;
        let kept = own.spend.take();
        cx.spawn(async move |this, cx| {
            let (summary, spend) = cx
                .background_executor()
                .spawn(async move {
                    let (path, now) = (usage::calls_path(), crate::agents::now_secs());
                    // Once: the calls Kyde made before it kept a record, from Claude Code's
                    // transcripts of its runs (they ran in the temp folder).
                    let ran_in = std::env::temp_dir().canonicalize().ok();
                    if let Some(dir) = ran_in.and_then(|t| crate::agents::claude_project_dir(&t)) {
                        let own = crate::agents::own_call_purpose;
                        if let Err(e) = usage::backfill(&path, &dir, now, own) {
                            eprintln!("kyde: couldn't read back Kyde's earlier Claude calls: {e}");
                        }
                    }
                    let summary = usage::summarize(&usage::read_calls(&path), now);
                    // Only a share of something needs the week's whole spend.
                    let spend = (summary.cost_usd > 0.0).then(|| {
                        let mut spend = kept
                            .filter(|s| s.since() == summary.since)
                            .unwrap_or_else(|| Spend::new(summary.since));
                        if let Some(home) = std::env::var_os("HOME") {
                            spend.scan(&PathBuf::from(home).join(".claude").join("projects"));
                        }
                        spend
                    });
                    (summary, spend)
                })
                .await;
            this.update(cx, |this, cx| {
                let own = &mut this.agents.own_use;
                own.all_usd = spend.as_ref().map(Spend::usd);
                own.spend = spend;
                own.summary = summary;
                own.reading = false;
                own.loaded = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Kyde's own calls' share of your week (0–1): `None` while it can't be told — no week
    /// reported (no subscription), or the week's spend not read yet.
    fn agents_own_share(&self) -> Option<f64> {
        let own = &self.agents.own_use;
        let s = &own.summary;
        if s.calls() == 0 {
            return Some(0.0);
        }
        Some(usage::share_of_week(s.cost_usd, own.all_usd?, s.week?.used))
    }

    /// Open the monitor's window, its figures read afresh.
    pub(crate) fn agents_open_own_use(&mut self, cx: &mut Context<Self>) {
        self.agents_read_own_use(cx);
        self.open_modal_window(ModalKind::OwnUse, "Kyde's Own Claude Use", 500.0, 660.0, cx);
    }

    /// Let Kyde run Claude by itself, or stop it — saved, and in force at once.
    fn agents_toggle_own_calls(&mut self, cx: &mut Context<Self>) {
        let on = !self.agents.cfg.own_calls;
        self.agents.cfg.own_calls = on;
        crate::agents::set_own_calls(on);
        self.agents_save(cx);
        cx.notify();
    }

    /// The monitor's line along the sidebar's foot: what Kyde's own calls took of your week.
    /// A click opens its window.
    pub(super) fn render_agents_own_use(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme::get();
        let own = &self.agents.own_use;
        let on = self.agents.cfg.own_calls;
        let calls = own.summary.calls();
        let value = if !own.loaded {
            "…".to_string()
        } else if calls == 0 {
            if on { "none this week" } else { "off" }.to_string()
        } else {
            let took = self.agents_own_share().map_or_else(
                || format!("{calls} call{}", if calls == 1 { "" } else { "s" }),
                |f| format!("{} of week", percent(f)),
            );
            if on {
                took
            } else {
                format!("{took} · off")
            }
        };
        div()
            .id("agents-own-use")
            .debug_selector(|| "agents-own-use".into())
            .group("agents-own-use")
            .tooltip(ui::tip(
                "Claude calls Kyde made by itself this week, with no prompt of yours behind \
                 them — click for the detail, and to switch them off",
            ))
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .gap_1p5()
            .mx_1p5()
            .mb_1p5()
            .px_2()
            .h(px(24.0))
            .rounded_md()
            .text_size(px(t.ui_font_size - 1.0))
            .text_color(t.line_number)
            .cursor_pointer()
            .hover({
                let over = chrome::side_hover(cx);
                move |d| d.bg(over).text_color(t.text)
            })
            .child(
                svg()
                    .path("icons/gauge.svg")
                    .size(px(13.0))
                    .flex_none()
                    .text_color(t.line_number)
                    .group_hover("agents-own-use", |s| s.text_color(t.text)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child("Kyde's own Claude use"),
            )
            .child(div().flex_none().child(SharedString::from(value)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.agents_open_own_use(cx)),
            )
            .into_any_element()
    }

    /// The monitor's window: Kyde's own calls this week — what for, what they used, their share
    /// of your week and how it's worked out — and the switch that stops them.
    pub(crate) fn render_own_use_body(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme::get();
        let own = &self.agents.own_use;
        let s = &own.summary;
        let on = self.agents.cfg.own_calls;
        let now = crate::agents::now_secs();
        let heading = match (s.calls(), self.agents_own_share()) {
            (0, _) if !on => "Off — Kyde makes no Claude calls of its own".to_string(),
            (0, _) => "None this week".to_string(),
            (_, Some(f)) => format!("{} of your week", percent(f)),
            (n, None) => format!("{n} calls this week"),
        };
        let since = format!(
            "Kyde's calls to Claude this week (it began {}), none of them prompts of yours.",
            crate::agents::ago_text(now - s.since)
        );
        let row = |label: &'static str, value: String| {
            div()
                .flex()
                .flex_row()
                .justify_between()
                .gap_4()
                .child(div().text_color(t.secondary_text).child(label))
                .child(div().text_color(t.text).child(SharedString::from(value)))
        };
        let section = |title: &'static str| div().pt_2().text_color(t.text).child(title);
        let week = match s.week {
            Some(w) => format!(
                "{:.0}% · resets in {}",
                w.used * 100.0,
                span(w.resets_at - now)
            ),
            None if s.calls() == 0 => "reported with Kyde's calls — none this week".into(),
            None => "not reported (no Claude subscription?)".into(),
        };
        let all = own.all_usd.map_or_else(
            || "read only while Kyde's calls cost something".into(),
            |usd| format!("{} at list prices", dollars(usd)),
        );
        let switch = div()
            .id("own-calls-switch")
            .debug_selector(|| "own-calls-switch".into())
            .flex()
            .flex_row()
            .items_start()
            .gap_2()
            .pt_2()
            .cursor_pointer()
            .child(div().pt(px(2.0)).child(crate::checkbox_box(on)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .text_color(t.text)
                            .child("Let Kyde call Claude by itself"),
                    )
                    .child(div().text_color(t.line_number).child(
                        "Haiku, on your Claude login: it asks whether a quiet tab's work is \
                         done (when that cleanup rule is on) and which quick actions to offer. \
                         Off, Kyde never runs Claude by itself — quick actions show the first \
                         three that apply.",
                    )),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.agents_toggle_own_calls(cx)),
            );
        let last = s
            .last_at
            .map_or_else(|| "—".into(), |at| crate::agents::ago_text(now - at));
        ui::confirm_body(heading, since)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(row("“Is it done?” checks", s.done_checks.to_string()))
                    .child(row("Quick-action picks", s.action_picks.to_string()))
                    .child(row("Tokens", tokens(s.tokens.total())))
                    .child(row("Cost at API list prices", dollars(s.cost_usd)))
                    .child(row("Latest call", last))
                    .child(section("Your week"))
                    .child(row("Used", week))
                    .child(row("All Claude Code use on this Mac", all)),
            )
            .child(div().text_color(t.line_number).child(
                "Claude Code reports your week only in whole percent, far coarser than one of \
                 these calls, so their share is worked out: their cost over everything Claude \
                 Code spent on this Mac this week, times how much of the week is used. Use it \
                 can't see — claude.ai, another computer — makes the share read high, never low. \
                 Prompts you send, or click to send (quick actions, reviews, issues), are yours \
                 and aren't counted here.",
            ))
            .child(ui::hr())
            .child(switch)
            .into_any_element()
    }
}

/// A share (0–1) as a percent with two significant figures: "0.014%", "0.25%", "3.1%".
fn percent(f: f64) -> String {
    let p = f * 100.0;
    if p <= 0.0 {
        "0%".into()
    } else if p < 0.001 {
        "<0.001%".into()
    } else if p < 1.0 {
        // Two significant figures: one decimal past the first non-zero one.
        let places = (1.0 - p.log10().floor()) as usize;
        format!("{p:.places$}%")
    } else {
        format!("{p:.1}%")
    }
}

/// US dollars: cents under $10, whole dollars with thousands separators above.
fn dollars(usd: f64) -> String {
    if usd < 10.0 {
        return format!("${usd:.2}");
    }
    let whole = format!("{:.0}", usd.round());
    let mut out = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("${out}")
}

/// A token count, short: "940", "12.4k", "2.2M".
fn tokens(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}k", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// A time ahead, short: "1 d 18 h", "3 h 5 min", "12 min".
fn span(secs: i64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    match (d, h) {
        (d, h) if d > 0 => format!("{d} d {h} h"),
        (_, h) if h > 0 => format!("{h} h {m} min"),
        _ => format!("{} min", m.max(0)),
    }
}
