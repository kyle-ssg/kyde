//! Text tooltips (gpui 0.2.2 ships no ready-made one), styled to match the chrome.

use gpui::prelude::*;
use gpui::{div, px, AnyView, App, Context, SharedString, Window};
use kyde_theme as theme;

/// The tooltip view itself — a small bordered chip of UI text.
pub struct Tip(pub SharedString);

impl gpui::Render for Tip {
    fn render(&mut self, _w: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::get();
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(t.bg_light)
            .border_1()
            .border_color(t.divider)
            .text_color(t.text)
            .font_family(theme::font::ui_family())
            .text_size(px(t.ui_font_size))
            .shadow_lg()
            .child(self.0.clone())
    }
}

/// A tooltip with a bold title line over its text.
pub struct TitledTip {
    /// The bold first line.
    pub title: SharedString,
    /// What follows it.
    pub text: SharedString,
}

/// The widest a [`TitledTip`] gets before its text wraps.
const TITLED_MAX_W: f32 = 360.0;

impl gpui::Render for TitledTip {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::get();
        let family = theme::font::ui_family();
        let size = px(t.ui_font_size);
        // A tooltip is laid out with no width to fill, so text under a mere `max_w` is
        // measured on one line and then painted wrapped — out of the bottom of its box. A
        // width of its own (the text's, up to the most it gets) has it measured as painted.
        let line_w = |text: &SharedString, weight| {
            let font = gpui::Font {
                weight,
                ..gpui::font(family)
            };
            text.lines()
                .map(|line| {
                    let run = gpui::TextRun {
                        len: line.len(),
                        font: font.clone(),
                        color: gpui::Hsla::default(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line = SharedString::from(line.to_string());
                    f32::from(
                        window
                            .text_system()
                            .shape_line(line, size, &[run], None)
                            .width,
                    )
                })
                .fold(0.0, f32::max)
        };
        let text_w = line_w(&self.title, gpui::FontWeight::SEMIBOLD)
            .max(line_w(&self.text, gpui::FontWeight::default()));
        // The padding (8 px a side) and the border, and a pixel so a fit never wraps.
        let w = (text_w + 16.0 + 2.0 + 1.0).ceil().min(TITLED_MAX_W);
        div()
            .w(px(w))
            .px_2()
            .py_1()
            .rounded_md()
            .bg(t.bg_light)
            .border_1()
            .border_color(t.divider)
            .text_color(t.text)
            .font_family(family)
            .text_size(size)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(
                div()
                    .debug_selector(|| "tip-title".into())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .debug_selector(|| "tip-text".into())
                    .text_color(t.secondary_text)
                    .child(self.text.clone()),
            )
    }
}

/// A [`TitledTip`] builder for `.tooltip(..)`: `el.tooltip(tip_titled("Push", "To origin"))`.
pub fn tip_titled(
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let (title, text) = (title.into(), text.into());
    move |_w, cx| {
        cx.new(|_| TitledTip {
            title: title.clone(),
            text: text.clone(),
        })
        .into()
    }
}

/// A tooltip builder for `.tooltip(..)`: `el.tooltip(tip("Fetch"))`.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_w, cx| cx.new(|_| Tip(text.clone())).into()
}
